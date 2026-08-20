use crate::{
    I18N,
    app::{APP_BROKER, graphs_window::plot::PlotColorScheme, msg::AppMsg},
};
use gtk::{
    gdk,
    prelude::{
        AdjustmentExt as _, BoxExt as _, ButtonExt as _, CheckButtonExt as _,
        DrawingAreaExtManual as _, EditableExt as _, EventControllerExt as _, FrameExt as _,
        GestureSingleExt as _, GtkWindowExt as _, OrientableExt as _, PopoverExt as _,
        RangeExt as _, ScaleExt as _, WidgetExt as _,
    },
};
use i18n_embed_fl::fl;
use lact_schema::{
    ClocksTable, NvidiaClockDomain, NvidiaMultiDomainVfInfo, NvidiaPrivateApiState, NvidiaVfDomain,
    config::{BlackwellContractBinding, BlackwellControlConfiguration, CompositeOffsetState},
};
use plotters::{
    chart::{ChartBuilder, SeriesLabelPosition},
    prelude::{Circle, Cross, EmptyElement, IntoDrawingArea as _, Rectangle, Text},
    series::{AreaSeries, DashedLineSeries, LineSeries, PointSeries},
    style::{Color as _, ShapeStyle, TextStyle, text_anchor::Pos},
};
use plotters_cairo::CairoBackend;
use relm4::{
    ComponentParts, ComponentSender, RelmObjectExt as _, RelmWidgetExt as _, binding::BoolBinding,
    css,
};
use std::{
    cell::{Cell, RefCell},
    cmp,
    fmt::Write as _,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

// Keep these aligned with the existing NVIDIA VfCurveEditor so both editors
// have the same hit target and vertical framing.
const POINT_VOLTAGE_HOVER_MARGIN: f64 = 0.01;
const POINT_FREQ_HOVER_MARGIN: f64 = 0.03;
const MIN_VISIBLE_FREQ_RANGE_PADDING_MHZ: i64 = 200;
// Reproduced on the pinned R610.57.04 contract: a requested spike propagates
// left until adjacent rises are at most 390 MHz, and right until the native
// curve catches up. This is a preview of observed solver behavior, not a
// vendor-published invariant.
const OBSERVED_MAX_ADJACENT_RISE_KHZ: i64 = 390_000;
const ADJUSTMENT_INPUT_DEBOUNCE: Duration = Duration::from_millis(40);

#[derive(Clone, Default)]
struct InputDebouncer {
    pending: Rc<RefCell<Option<gtk::glib::SourceId>>>,
}

impl InputDebouncer {
    fn schedule(&self, callback: impl FnOnce() + 'static) {
        if let Some(source) = self.pending.borrow_mut().take() {
            source.remove();
        }
        let pending = self.pending.clone();
        let source = gtk::glib::timeout_add_local_once(ADJUSTMENT_INPUT_DEBOUNCE, move || {
            pending.borrow_mut().take();
            callback();
        });
        *self.pending.borrow_mut() = Some(source);
    }
}

#[derive(Clone, Default)]
struct AdjustmentInputDebouncers {
    xbar_domain: InputDebouncer,
    sys_domain: InputDebouncer,
    nvd_domain: InputDebouncer,
    composite_msvdd: InputDebouncer,
    xbar_msvdd: InputDebouncer,
    sys_msvdd: InputDebouncer,
    nvd_msvdd: InputDebouncer,
    propagation: InputDebouncer,
}

#[derive(Clone)]
pub struct MsvddCurveViewer {
    info: Rc<RefCell<Option<NvidiaMultiDomainVfInfo>>>,
    draft: Rc<RefCell<Option<BlackwellControlConfiguration>>>,
    draft_dirty: Rc<Cell<bool>>,
    show_xbar: Rc<Cell<bool>>,
    show_sys: Rc<Cell<bool>>,
    show_nvd: Rc<Cell<bool>>,
    edit_domain: Rc<Cell<NvidiaClockDomain>>,
    selected_point: Rc<Cell<u16>>,
    global_settings_changed: BoolBinding,
    allow_point_editing: BoolBinding,
    visible_range_start: Option<gtk::Adjustment>,
    visible_range_end: Option<gtk::Adjustment>,
    cursor_position: Rc<Cell<Option<(f64, f64)>>>,
    hovered_coords: Rc<Cell<Option<(i64, i64)>>>,
    hovered_point: Rc<Cell<Option<u16>>>,
    dragging_point: Rc<Cell<Option<u16>>>,
    drag_changed: Rc<Cell<bool>>,
    drag_modifiers: Rc<Cell<gdk::ModifierType>>,
    cached_y_spec: Rc<Cell<Option<(i64, i64)>>>,
    selected_range_start: Rc<Cell<Option<i64>>>,
    selected_range_end: Rc<Cell<Option<i64>>>,
    xbar_offset_adjustment: Option<gtk::Adjustment>,
    sys_offset_adjustment: Option<gtk::Adjustment>,
    nvd_offset_adjustment: Option<gtk::Adjustment>,
    msvdd_offset_adjustment: Option<gtk::Adjustment>,
    xbar_msvdd_offset_adjustment: Option<gtk::Adjustment>,
    sys_msvdd_offset_adjustment: Option<gtk::Adjustment>,
    nvd_msvdd_offset_adjustment: Option<gtk::Adjustment>,
    propagation_ratio_adjustment: Option<gtk::Adjustment>,
    adjustment_input_debouncers: AdjustmentInputDebouncers,
    syncing_adjustments: Rc<Cell<bool>>,
}

impl Default for MsvddCurveViewer {
    fn default() -> Self {
        Self {
            info: Rc::default(),
            draft: Rc::default(),
            draft_dirty: Rc::default(),
            show_xbar: Rc::new(Cell::new(true)),
            show_sys: Rc::new(Cell::new(true)),
            show_nvd: Rc::new(Cell::new(true)),
            edit_domain: Rc::new(Cell::new(NvidiaClockDomain::Xbar)),
            selected_point: Rc::default(),
            global_settings_changed: BoolBinding::new(false),
            allow_point_editing: BoolBinding::new(false),
            visible_range_start: None,
            visible_range_end: None,
            cursor_position: Rc::new(Cell::new(None)),
            hovered_coords: Rc::new(Cell::new(None)),
            hovered_point: Rc::new(Cell::new(None)),
            dragging_point: Rc::new(Cell::new(None)),
            drag_changed: Rc::new(Cell::new(false)),
            drag_modifiers: Rc::new(Cell::new(gdk::ModifierType::empty())),
            cached_y_spec: Rc::new(Cell::new(None)),
            selected_range_start: Rc::new(Cell::new(None)),
            selected_range_end: Rc::new(Cell::new(None)),
            xbar_offset_adjustment: None,
            sys_offset_adjustment: None,
            nvd_offset_adjustment: None,
            msvdd_offset_adjustment: None,
            xbar_msvdd_offset_adjustment: None,
            sys_msvdd_offset_adjustment: None,
            nvd_msvdd_offset_adjustment: None,
            propagation_ratio_adjustment: None,
            adjustment_input_debouncers: AdjustmentInputDebouncers::default(),
            syncing_adjustments: Rc::new(Cell::new(false)),
        }
    }
}

#[derive(Debug)]
pub enum MsvddCurveViewerMsg {
    Show,
    Clocks {
        table: Option<Arc<ClocksTable>>,
        configured: Option<Box<BlackwellControlConfiguration>>,
    },
    SetVisible(NvidiaClockDomain, bool),
    EditDomain(NvidiaClockDomain),
    SetDomainOffsetMhz(NvidiaClockDomain, f64),
    SetCompositeMsvddMv(f64),
    SetDomainMsvddMv(NvidiaClockDomain, f64),
    SetPropagationRatio(f64),
    SetPropagationExperimental(bool),
    SetNvdExperimental(bool),
    CursorUpdate {
        x: f64,
        y: f64,
        modifiers: gdk::ModifierType,
    },
    DragStart,
    DragEnd,
    FlattenCurve,
    FlattenSelection,
    ResetDraft,
}

#[relm4::component(pub)]
impl relm4::Component for MsvddCurveViewer {
    type Init = BoolBinding;
    type Input = MsvddCurveViewerMsg;
    type Output = ();
    type CommandOutput = ();

    view! {
        #[root]
        adw::Window {
            set_hide_on_close: true,
            set_default_size: (1180, 820),
            set_title: Some(&fl!(I18N, "msvdd-vf-curve-viewer")),

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {},

                #[wrap(Some)]
                set_content = &gtk::ScrolledWindow {
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_vscrollbar_policy: gtk::PolicyType::Automatic,
                    set_vexpand: true,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_margin_all: 10,
                        set_spacing: 8,

                    gtk::Label {
                        set_markup: &fl!(I18N, "msvdd-vf-local-draft-warning"),
                        set_wrap: true,
                        set_halign: gtk::Align::Start,
                        add_css_class: "warning",
                    },

                    gtk::Label {
                        set_label: &fl!(I18N, "msvdd-vf-constraint-note"),
                        set_wrap: true,
                        set_halign: gtk::Align::Start,
                    },

                    #[name = "contract_label"]
                    gtk::Label {
                        set_wrap: true,
                        set_selectable: true,
                        set_halign: gtk::Align::Start,
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 18,
                        set_halign: gtk::Align::Center,

                        gtk::Label {
                            set_label: &fl!(I18N, "msvdd-vf-visible-curves"),
                        },
                        gtk::CheckButton {
                            set_label: Some("XBAR"),
                            #[watch]
                            set_active: model.show_xbar.get(),
                            connect_toggled[sender] => move |button| {
                                sender.input(MsvddCurveViewerMsg::SetVisible(
                                    NvidiaClockDomain::Xbar,
                                    button.is_active(),
                                ));
                            },
                        },
                        gtk::CheckButton {
                            set_label: Some("SYS"),
                            #[watch]
                            set_active: model.show_sys.get(),
                            connect_toggled[sender] => move |button| {
                                sender.input(MsvddCurveViewerMsg::SetVisible(
                                    NvidiaClockDomain::Sys,
                                    button.is_active(),
                                ));
                            },
                        },
                        gtk::CheckButton {
                            set_label: Some("NVD"),
                            #[watch]
                            set_active: model.show_nvd.get(),
                            connect_toggled[sender] => move |button| {
                                sender.input(MsvddCurveViewerMsg::SetVisible(
                                    NvidiaClockDomain::Nvd,
                                    button.is_active(),
                                ));
                            },
                        },
                    },

                    #[name = "drawing_area"]
                    gtk::DrawingArea {
                        set_expand: true,
                        set_height_request: 500,
                        set_margin_all: 10,

                        set_draw_func[model] => move |_, ctx, width, height| {
                            model.draw_chart(ctx, width, height, PlotColorScheme::current());
                        },

                        add_controller = gtk::GestureClick {
                            connect_pressed[sender] => move |gesture, _, x, y| {
                                let modifiers = gesture.current_event_state();
                                sender.input(MsvddCurveViewerMsg::DragStart);
                                sender.input(MsvddCurveViewerMsg::CursorUpdate { x, y, modifiers });
                            },
                            connect_released[sender] => move |_, _, _x, _y| {
                                sender.input(MsvddCurveViewerMsg::DragEnd);
                            },
                        },

                        add_controller = gtk::GestureClick {
                            set_button: gdk::BUTTON_SECONDARY,
                            connect_pressed[drawing_area, point_menu, model] => move |_, _, x, y| {
                                if model.hovered_point.get().is_none()
                                    || !model.point_editing_enabled()
                                {
                                    return;
                                }
                                point_menu.set_parent(&drawing_area);
                                point_menu.set_pointing_to(Some(&gdk::Rectangle::new(
                                    x as i32,
                                    y as i32,
                                    1,
                                    1,
                                )));
                                point_menu.popup();
                            },
                        },

                        add_controller = gtk::EventControllerMotion {
                            connect_motion[sender] => move |motion, x, y| {
                                let modifiers = motion.current_event_state();
                                sender.input(MsvddCurveViewerMsg::CursorUpdate { x, y, modifiers });
                            },
                        },

                        #[watch]
                        set_cursor: if model.dragging_point.get().is_some() {
                            gdk::Cursor::from_name("move", None)
                        } else if model.selected_range_start.get().is_some()
                            && model.selected_range_end.get().is_none()
                        {
                            gdk::Cursor::from_name("col-resize", None)
                        } else {
                            None
                        }.as_ref(),
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 5,
                        set_margin_horizontal: 5,

                        gtk::Label {
                            set_label: &fl!(I18N, "vf-curve-visible-range"),
                            add_css_class: "heading",
                        },
                        gtk::Scale {
                            set_adjustment: model.visible_range_start.as_ref().unwrap(),
                            set_draw_value: true,
                            set_width_request: 150,
                            set_value_pos: gtk::PositionType::Right,
                            set_digits: 0,
                        },
                        gtk::Label {
                            set_label: &fl!(I18N, "vf-curve-visible-range-to"),
                            add_css_class: "heading",
                        },
                        gtk::Scale {
                            set_adjustment: model.visible_range_end.as_ref().unwrap(),
                            set_draw_value: true,
                            set_width_request: 150,
                            set_value_pos: gtk::PositionType::Right,
                            set_digits: 0,
                        },
                        gtk::CheckButton {
                            set_label: Some(&fl!(I18N, "vf-curve-enable-editing")),
                            set_halign: gtk::Align::End,
                            set_hexpand: true,
                            add_css_class: "warning",
                            add_binding: (&model.allow_point_editing, "active"),
                            #[watch]
                            set_sensitive: model.point_editable(),
                            connect_toggled[drawing_area] => move |_| {
                                drawing_area.queue_draw();
                            },
                        },
                        gtk::Button {
                            set_label: &fl!(I18N, "default-button"),
                            add_css_class: css::DESTRUCTIVE_ACTION,
                            connect_clicked => MsvddCurveViewerMsg::ResetDraft,
                        },
                        gtk::Button {
                            set_label: &fl!(I18N, "apply-button"),
                            add_binding: (&model.global_settings_changed, "sensitive"),
                            add_css_class: css::SUGGESTED_ACTION,
                            connect_clicked => move |_| {
                                APP_BROKER.send(AppMsg::ApplyChanges);
                            },
                        },
                    },

                    gtk::Frame {
                        set_label: Some(&fl!(I18N, "msvdd-vf-local-request")),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_margin_all: 8,
                            set_spacing: 6,

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 12,

                                gtk::Label {
                                    set_label: &fl!(I18N, "msvdd-vf-edit-domain"),
                                },
                                #[name = "edit_xbar"]
                                gtk::CheckButton {
                                    set_label: Some("XBAR"),
                                    #[watch]
                                    set_active: model.edit_domain.get() == NvidiaClockDomain::Xbar,
                                    connect_toggled[sender] => move |button| {
                                        if button.is_active() {
                                            sender.input(MsvddCurveViewerMsg::EditDomain(
                                                NvidiaClockDomain::Xbar,
                                            ));
                                        }
                                    },
                                },
                                gtk::CheckButton {
                                    set_label: Some("SYS"),
                                    set_group: Some(&edit_xbar),
                                    #[watch]
                                    set_active: model.edit_domain.get() == NvidiaClockDomain::Sys,
                                    connect_toggled[sender] => move |button| {
                                        if button.is_active() {
                                            sender.input(MsvddCurveViewerMsg::EditDomain(
                                                NvidiaClockDomain::Sys,
                                            ));
                                        }
                                    },
                                },
                                gtk::CheckButton {
                                    set_label: Some("NVD"),
                                    set_group: Some(&edit_xbar),
                                    #[watch]
                                    set_active: model.edit_domain.get() == NvidiaClockDomain::Nvd,
                                    connect_toggled[sender] => move |button| {
                                        if button.is_active() {
                                            sender.input(MsvddCurveViewerMsg::EditDomain(
                                                NvidiaClockDomain::Nvd,
                                            ));
                                        }
                                    },
                                },
                                gtk::CheckButton {
                                    set_label: Some(&fl!(I18N, "msvdd-vf-enable-nvd-draft")),
                                    #[watch]
                                    set_visible: model.edit_domain.get() == NvidiaClockDomain::Nvd,
                                    #[watch]
                                    set_sensitive: model.contract_verified(),
                                    #[watch]
                                    set_active: model.nvd_experimental(),
                                    connect_toggled[sender] => move |button| {
                                        sender.input(MsvddCurveViewerMsg::SetNvdExperimental(
                                            button.is_active(),
                                        ));
                                    },
                                },
                                gtk::Button {
                                    set_label: &fl!(I18N, "msvdd-vf-reset-draft"),
                                    #[watch]
                                    set_sensitive: model.contract_verified(),
                                    connect_clicked => MsvddCurveViewerMsg::ResetDraft,
                                },
                            },

                            #[name = "domain_summary_label"]
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_selectable: true,
                                add_css_class: "monospace",
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-xbar-domain-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.xbar_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Xbar),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.xbar_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Xbar),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.xbar_domain.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainOffsetMhz(
                                                NvidiaClockDomain::Xbar,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "MHz",
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-sys-domain-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.sys_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Sys),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.sys_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Sys),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.sys_domain.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainOffsetMhz(
                                                NvidiaClockDomain::Sys,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "MHz",
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-nvd-domain-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.nvd_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Nvd),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.nvd_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.domain_offset_editable(NvidiaClockDomain::Nvd),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.nvd_domain.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainOffsetMhz(
                                                NvidiaClockDomain::Nvd,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "MHz",
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-msvdd-composite"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.msvdd_editable(),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.msvdd_editable(),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.composite_msvdd.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetCompositeMsvddMv(
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "mV",
                                },
                            },

                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_wrap: true,
                                set_label: &fl!(I18N, "msvdd-vf-msvdd-independent-note"),
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-xbar-msvdd-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.xbar_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Xbar),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.xbar_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Xbar),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.xbar_msvdd.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainMsvddMv(
                                                NvidiaClockDomain::Xbar,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "mV",
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-sys-msvdd-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.sys_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Sys),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.sys_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Sys),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.sys_msvdd.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainMsvddMv(
                                                NvidiaClockDomain::Sys,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "mV",
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-nvd-msvdd-offset"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.nvd_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Nvd),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.nvd_msvdd_offset_adjustment.as_ref().unwrap(),
                                    set_digits: 3,
                                    set_width_chars: 10,
                                    #[watch]
                                    set_sensitive: model.msvdd_domain_editable(NvidiaClockDomain::Nvd),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.nvd_msvdd.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetDomainMsvddMv(
                                                NvidiaClockDomain::Nvd,
                                                value,
                                            ));
                                        });
                                    },
                                },
                                gtk::Label {
                                    set_label: "mV",
                                },
                            },

                            #[name = "msvdd_range_label"]
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_wrap: true,
                            },

                            #[name = "msvdd_status_label"]
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_selectable: true,
                                set_wrap: true,
                                add_css_class: "monospace",
                            },

                        },
                    },

                    gtk::Frame {
                        set_label: Some(&fl!(I18N, "msvdd-vf-propagation")),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_margin_all: 8,
                            set_spacing: 6,

                            #[name = "propagation_summary_label"]
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                set_selectable: true,
                                add_css_class: "monospace",
                            },

                            gtk::CheckButton {
                                set_label: Some(&fl!(I18N, "msvdd-vf-propagation-enable-experimental")),
                                #[watch]
                                set_active: model.propagation_experimental(),
                                #[watch]
                                set_sensitive: model.contract_verified(),
                                connect_toggled[sender] => move |button| {
                                    sender.input(MsvddCurveViewerMsg::SetPropagationExperimental(
                                        button.is_active(),
                                    ));
                                },
                            },

                            gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 8,

                                gtk::Label {
                                    set_width_chars: 22,
                                    set_xalign: 0.0,
                                    set_label: &fl!(I18N, "msvdd-vf-propagation-ratio"),
                                },
                                gtk::Scale {
                                    set_adjustment: model.propagation_ratio_adjustment.as_ref().unwrap(),
                                    set_orientation: gtk::Orientation::Horizontal,
                                    set_hexpand: true,
                                    set_draw_value: false,
                                    #[watch]
                                    set_sensitive: model.propagation_editable(),
                                },
                                gtk::SpinButton {
                                    set_adjustment: model.propagation_ratio_adjustment.as_ref().unwrap(),
                                    set_digits: 9,
                                    set_width_chars: 15,
                                    #[watch]
                                    set_sensitive: model.propagation_editable(),
                                    connect_value_changed[model, sender] => move |button| {
                                        if model.syncing_adjustments.get() {
                                            return;
                                        }
                                        let sender = sender.clone();
                                        let value = button.value();
                                        model.adjustment_input_debouncers.propagation.schedule(move || {
                                            sender.input(MsvddCurveViewerMsg::SetPropagationRatio(
                                                value,
                                            ));
                                        });
                                    },
                                },
                                #[name = "propagation_raw_label"]
                                gtk::Label {
                                    set_width_chars: 12,
                                    set_xalign: 0.0,
                                    add_css_class: "monospace",
                                },
                            },

                            gtk::Label {
                                set_label: &fl!(I18N, "msvdd-vf-propagation-local-note"),
                                set_wrap: true,
                                set_xalign: 0.0,
                            },

                            #[name = "propagation_drawing_area"]
                            gtk::DrawingArea {
                                set_height_request: 260,
                                set_hexpand: true,
                                set_draw_func[model] => move |_, ctx, width, height| {
                                    model.draw_propagation_chart(
                                        ctx,
                                        width,
                                        height,
                                        PlotColorScheme::current(),
                                    );
                                },
                            },
                        },
                    },

                        #[name = "offsets_label"]
                        gtk::Label {
                            set_selectable: true,
                            set_wrap: true,
                            set_halign: gtk::Align::Start,
                            add_css_class: "monospace",
                        },
                    },
                },
            },
        },

        #[name = "point_menu"]
        gtk::Popover {
            add_css_class: "menu",
            connect_closed => |popover| {
                popover.unparent();
            },
            gtk::Box {
                add_css_class: "flat",
                set_orientation: gtk::Orientation::Vertical,
                gtk::Button {
                    set_label: &fl!(I18N, "vf-curve-flatten-selection"),
                    connect_clicked => MsvddCurveViewerMsg::FlattenSelection,
                    connect_clicked[point_menu] => move |_| {
                        point_menu.popdown();
                    },
                    add_css_class: "flat",
                    #[watch]
                    set_visible: model.selected_range_start.get().is_some()
                        && model.selected_range_end.get().is_some(),
                },
                gtk::Button {
                    set_label: &fl!(I18N, "vf-curve-flatten-right"),
                    connect_clicked => MsvddCurveViewerMsg::FlattenCurve,
                    connect_clicked[point_menu] => move |_| {
                        point_menu.popdown();
                    },
                    add_css_class: "flat",
                },
            },
        },
    }

    fn init(
        global_settings_changed: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Self::with_adjustments(global_settings_changed);
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        msg: Self::Input,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        let cursor_only = matches!(&msg, MsvddCurveViewerMsg::CursorUpdate { .. });
        let redraw_main = matches!(
            &msg,
            MsvddCurveViewerMsg::Show
                | MsvddCurveViewerMsg::Clocks { .. }
                | MsvddCurveViewerMsg::SetVisible(_, _)
                | MsvddCurveViewerMsg::EditDomain(_)
                | MsvddCurveViewerMsg::SetDomainOffsetMhz(_, _)
                | MsvddCurveViewerMsg::SetCompositeMsvddMv(_)
                | MsvddCurveViewerMsg::SetDomainMsvddMv(_, _)
                | MsvddCurveViewerMsg::SetNvdExperimental(_)
                | MsvddCurveViewerMsg::CursorUpdate { .. }
                | MsvddCurveViewerMsg::DragStart
                | MsvddCurveViewerMsg::DragEnd
                | MsvddCurveViewerMsg::FlattenCurve
                | MsvddCurveViewerMsg::FlattenSelection
                | MsvddCurveViewerMsg::ResetDraft
        );
        let redraw_propagation = matches!(
            &msg,
            MsvddCurveViewerMsg::Show
                | MsvddCurveViewerMsg::Clocks { .. }
                | MsvddCurveViewerMsg::SetPropagationRatio(_)
                | MsvddCurveViewerMsg::ResetDraft
        );
        match msg {
            MsvddCurveViewerMsg::Show => root.present(),
            MsvddCurveViewerMsg::Clocks { table, configured } => {
                let info = table.as_deref().and_then(|table| match table {
                    ClocksTable::Nvidia(table) => table.multi_domain_vf.as_deref().cloned(),
                    _ => None,
                });
                self.load_snapshot(info, configured.map(|configured| *configured));
                if self.info.borrow().is_none() {
                    root.set_visible(false);
                }
            }
            MsvddCurveViewerMsg::SetVisible(domain, visible) => match domain {
                NvidiaClockDomain::Xbar => self.show_xbar.set(visible),
                NvidiaClockDomain::Sys => self.show_sys.set(visible),
                NvidiaClockDomain::Nvd => self.show_nvd.set(visible),
                NvidiaClockDomain::Gpc => {}
            },
            MsvddCurveViewerMsg::EditDomain(domain) => {
                self.select_edit_domain(domain);
            }
            MsvddCurveViewerMsg::SetDomainOffsetMhz(domain, value) => {
                if self.domain_offset_editable(domain) {
                    let value = mhz_to_khz(value);
                    if self.draft_domain_offset(domain) != Some(value)
                        && let Some(draft) = self.draft.borrow_mut().as_mut()
                    {
                        draft
                            .domains
                            .entry(domain)
                            .or_default()
                            .frequency_offset_khz = Some(value);
                        self.mark_draft_changed();
                    }
                }
            }
            MsvddCurveViewerMsg::SetCompositeMsvddMv(value) => {
                if self.msvdd_editable() {
                    let value = mv_to_uv(value);
                    if self.composite_msvdd_value() != Some(value)
                        && let Some(draft) = self.draft.borrow_mut().as_mut()
                    {
                        draft.set_composite_msvdd_offset(value);
                        self.mark_draft_changed();
                    }
                }
            }
            MsvddCurveViewerMsg::SetDomainMsvddMv(domain, value) => {
                if self.msvdd_domain_editable(domain) {
                    let value = mv_to_uv(value);
                    if self.draft_voltage_offset(domain) != Some(value)
                        && let Some(draft) = self.draft.borrow_mut().as_mut()
                    {
                        draft.domains.entry(domain).or_default().msvdd_offset_uv = Some(value);
                        self.mark_draft_changed();
                    }
                }
            }
            MsvddCurveViewerMsg::SetPropagationRatio(value) => {
                if self.propagation_editable() {
                    let value = ratio_to_u16_16(value);
                    if self.draft_propagation_ratio() != Some(value)
                        && let Some(draft) = self.draft.borrow_mut().as_mut()
                    {
                        draft.gpc_to_xbar_ratio_u16_16 = Some(value);
                        self.mark_draft_changed();
                    }
                }
            }
            MsvddCurveViewerMsg::SetPropagationExperimental(enabled) => {
                if self.contract_verified()
                    && self.propagation_experimental() != enabled
                    && let Some(draft) = self.draft.borrow_mut().as_mut()
                {
                    draft.allow_unverified_propagation_control = enabled;
                    self.mark_draft_changed();
                }
            }
            MsvddCurveViewerMsg::SetNvdExperimental(enabled) => {
                if self.contract_verified() && self.nvd_experimental() != enabled {
                    let runtime = self
                        .info
                        .borrow()
                        .as_ref()
                        .and_then(|info| {
                            info.domains
                                .iter()
                                .find(|domain| domain.domain == NvidiaClockDomain::Nvd)
                        })
                        .cloned();
                    if let Some(draft) = self.draft.borrow_mut().as_mut() {
                        let nvd = draft.domains.entry(NvidiaClockDomain::Nvd).or_default();
                        nvd.experimental = enabled;
                        if !enabled && let Some(runtime) = runtime {
                            nvd.frequency_offset_khz = runtime.clock_offset_khz;
                            nvd.point_offsets_khz.clear();
                            nvd.point_offsets_khz.extend(
                                runtime
                                    .points
                                    .iter()
                                    .filter(|point| point.control_freq_offset_khz != 0)
                                    .map(|point| (point.index, point.control_freq_offset_khz)),
                            );
                        }
                        self.mark_draft_changed();
                    }
                }
            }
            MsvddCurveViewerMsg::CursorUpdate { x, y, modifiers } => {
                self.cursor_position.set(Some((x, y)));
                self.drag_modifiers.set(modifiers);
            }
            MsvddCurveViewerMsg::DragStart => {
                if !self.point_editing_enabled() {
                    return;
                }
                self.cached_y_spec.take();
                self.drag_changed.set(false);
                if let Some(point) = self.hovered_point.get() {
                    self.selected_point.set(point);
                    self.dragging_point.set(Some(point));
                } else {
                    self.selected_range_start
                        .set(self.hovered_coords.get().map(|(voltage, _)| voltage));
                    self.selected_range_end.set(None);
                }
            }
            MsvddCurveViewerMsg::DragEnd => {
                let was_dragging = self.dragging_point.take().is_some();
                self.cached_y_spec.take();
                if was_dragging && self.drag_changed.replace(false) {
                    self.mark_draft_changed();
                } else if self.point_editing_enabled()
                    && let Some(selected_start) = self.selected_range_start.get()
                {
                    let selected_end = self.hovered_coords.get().map(|(voltage, _)| voltage);
                    if selected_end.is_some_and(|selected_end| {
                        self.selected_domain_snapshot().is_some_and(|domain| {
                            domain.points.iter().any(|point| {
                                let voltage = i64::from(point.effective_voltage_uv) / 1000;
                                cmp::min(selected_start, selected_end) < voltage
                                    && voltage < cmp::max(selected_start, selected_end)
                            })
                        })
                    }) {
                        self.selected_range_end.set(selected_end);
                    } else {
                        self.clear_selection();
                    }
                }
            }
            MsvddCurveViewerMsg::FlattenCurve => {
                if let Some(point) = self.hovered_point.get() {
                    self.flatten_from(point, false);
                }
            }
            MsvddCurveViewerMsg::FlattenSelection => {
                if let Some(point) = self.hovered_point.get() {
                    self.flatten_from(point, true);
                }
            }
            MsvddCurveViewerMsg::ResetDraft => {
                if let Some(info) = self.info.borrow().as_ref() {
                    *self.draft.borrow_mut() = draft_from_runtime(info);
                    self.draft_dirty.set(true);
                    self.clear_selection();
                    APP_BROKER.send(AppMsg::SettingsChanged);
                }
            }
        }

        if cursor_only {
            self.update_view(widgets, sender);
            widgets.drawing_area.queue_draw();
            return;
        }

        self.sync_adjustments();
        widgets.contract_label.set_label(&self.contract_text());
        widgets
            .domain_summary_label
            .set_label(&self.selected_domain_text());
        widgets
            .msvdd_range_label
            .set_label(&self.msvdd_range_text());
        widgets
            .msvdd_status_label
            .set_label(&self.msvdd_status_text());
        widgets.offsets_label.set_label(&self.offsets_text());
        widgets
            .propagation_summary_label
            .set_label(&self.propagation_text());
        widgets
            .propagation_raw_label
            .set_label(&self.propagation_raw_text());
        self.update_view(widgets, sender);
        if redraw_main {
            widgets.drawing_area.queue_draw();
        }
        if redraw_propagation {
            widgets.propagation_drawing_area.queue_draw();
        }
    }
}

impl MsvddCurveViewer {
    fn with_adjustments(global_settings_changed: BoolBinding) -> Self {
        Self {
            global_settings_changed,
            visible_range_start: Some(gtk::Adjustment::new(30.0, 0.0, 100.0, 1.0, 10.0, 0.0)),
            visible_range_end: Some(gtk::Adjustment::new(100.0, 0.0, 100.0, 1.0, 10.0, 0.0)),
            xbar_offset_adjustment: Some(gtk::Adjustment::new(0.0, -1.0, 1.0, 7.5, 15.0, 0.0)),
            sys_offset_adjustment: Some(gtk::Adjustment::new(0.0, -1.0, 1.0, 7.5, 15.0, 0.0)),
            nvd_offset_adjustment: Some(gtk::Adjustment::new(0.0, -15.0, 15.0, 7.5, 15.0, 0.0)),
            msvdd_offset_adjustment: Some(gtk::Adjustment::new(0.0, 0.0, 0.0, 5.0, 10.0, 0.0)),
            xbar_msvdd_offset_adjustment: Some(gtk::Adjustment::new(0.0, 0.0, 0.0, 5.0, 10.0, 0.0)),
            sys_msvdd_offset_adjustment: Some(gtk::Adjustment::new(0.0, 0.0, 0.0, 5.0, 10.0, 0.0)),
            nvd_msvdd_offset_adjustment: Some(gtk::Adjustment::new(0.0, 0.0, 0.0, 5.0, 10.0, 0.0)),
            propagation_ratio_adjustment: Some(gtk::Adjustment::new(
                0.0,
                0.0,
                f64::from(u32::MAX) / 65_536.0,
                1.0 / 65_536.0,
                1.0 / 256.0,
                0.0,
            )),
            ..Default::default()
        }
    }

    fn select_edit_domain(&self, domain: NvidiaClockDomain) {
        if domain != NvidiaClockDomain::Gpc {
            self.edit_domain.set(domain);
            match domain {
                NvidiaClockDomain::Xbar => self.show_xbar.set(true),
                NvidiaClockDomain::Sys => self.show_sys.set(true),
                NvidiaClockDomain::Nvd => self.show_nvd.set(true),
                NvidiaClockDomain::Gpc => {}
            }
            self.hovered_point.take();
            self.dragging_point.take();
            self.clear_selection();
            self.clamp_selected_point();
        }
    }

    pub fn get_draft_config(&self) -> Option<BlackwellControlConfiguration> {
        self.draft_dirty
            .get()
            .then(|| self.draft.borrow().clone())
            .flatten()
    }

    fn load_snapshot(
        &self,
        info: Option<NvidiaMultiDomainVfInfo>,
        configured: Option<BlackwellControlConfiguration>,
    ) {
        let preserved_draft = self
            .draft_dirty
            .get()
            .then(|| self.draft.borrow().clone())
            .flatten()
            .filter(|draft| {
                info.as_ref()
                    .is_some_and(|info| draft.contract_binding.matches_runtime(&info.contract))
            });
        let preserve_dirty = preserved_draft.is_some();
        let draft = info.as_ref().and_then(|info| {
            preserved_draft
                .or_else(|| {
                    configured
                        .filter(|config| config.contract_binding.matches_runtime(&info.contract))
                })
                .or_else(|| draft_from_runtime(info))
        });
        *self.info.borrow_mut() = info;
        *self.draft.borrow_mut() = draft;
        self.draft_dirty.set(preserve_dirty);
        self.clamp_selected_point();
        self.sync_adjustments();
    }

    fn mark_draft_changed(&self) {
        self.draft_dirty.set(true);
        APP_BROKER.send(AppMsg::SettingsChanged);
    }

    fn contract_verified(&self) -> bool {
        self.info.borrow().as_ref().is_some_and(|info| {
            info.contract.state == NvidiaPrivateApiState::Verified && self.draft.borrow().is_some()
        })
    }

    fn nvd_experimental(&self) -> bool {
        self.draft
            .borrow()
            .as_ref()
            .and_then(|draft| draft.domains.get(&NvidiaClockDomain::Nvd))
            .is_some_and(|domain| domain.experimental)
    }

    fn domain_offset_editable(&self, selected: NvidiaClockDomain) -> bool {
        if !self.contract_verified() || selected == NvidiaClockDomain::Gpc {
            return false;
        }
        if selected == NvidiaClockDomain::Nvd && !self.nvd_experimental() {
            return false;
        }
        self.info.borrow().as_ref().is_some_and(|info| {
            info.domains
                .iter()
                .find(|domain| domain.domain == selected)
                .is_some_and(|domain| {
                    match (domain.clock_offset_min_khz, domain.clock_offset_max_khz) {
                        (Some(min), Some(max)) if selected == NvidiaClockDomain::Nvd => matches!(
                            (
                                domain.clock_offset_validated_min_khz,
                                domain.clock_offset_validated_max_khz,
                            ),
                            (Some(validated_min), Some(validated_max))
                                if min.max(validated_min) <= max.min(validated_max)
                        ),
                        (Some(min), Some(max)) => min <= max,
                        _ => false,
                    }
                })
        })
    }

    fn msvdd_editable(&self) -> bool {
        self.contract_verified() && self.msvdd_range().is_some()
    }

    fn msvdd_domain_editable(&self, selected: NvidiaClockDomain) -> bool {
        self.contract_verified() && self.msvdd_domain_range(selected).is_some()
    }

    fn point_editable(&self) -> bool {
        if !self.contract_verified() {
            return false;
        }
        self.selected_domain_snapshot().is_some_and(|domain| {
            if domain.domain == NvidiaClockDomain::Nvd && !self.nvd_experimental() {
                return false;
            }
            self.point_offset_range(&domain, self.selected_point.get())
                .is_some()
        })
    }

    fn point_editing_enabled(&self) -> bool {
        self.allow_point_editing.value() && self.point_editable()
    }

    fn propagation_editable(&self) -> bool {
        self.contract_verified()
            && self
                .info
                .borrow()
                .as_ref()
                .and_then(|info| info.gpc_to_xbar_propagation.as_ref())
                .is_some_and(|propagation| {
                    (propagation.physical_adoption_validated || self.propagation_experimental())
                        && matches!(
                            (
                                propagation.validated_min_ratio_u16_16,
                                propagation.validated_max_ratio_u16_16,
                            ),
                            (Some(min), Some(max)) if min <= max
                        )
                })
    }

    fn propagation_experimental(&self) -> bool {
        self.draft
            .borrow()
            .as_ref()
            .is_some_and(|draft| draft.allow_unverified_propagation_control)
    }

    fn selected_domain_snapshot(&self) -> Option<NvidiaVfDomain> {
        let selected = self.edit_domain.get();
        self.info
            .borrow()
            .as_ref()?
            .domains
            .iter()
            .find(|domain| domain.domain == selected)
            .cloned()
    }

    #[cfg(test)]
    fn snapshot_domain(&self, selected: NvidiaClockDomain) -> Option<NvidiaVfDomain> {
        self.info
            .borrow()
            .as_ref()?
            .domains
            .iter()
            .find(|domain| domain.domain == selected)
            .cloned()
    }

    fn draft_domain_offset(&self, domain: NvidiaClockDomain) -> Option<i32> {
        self.draft
            .borrow()
            .as_ref()
            .and_then(|draft| draft.domains.get(&domain))
            .and_then(|domain| domain.frequency_offset_khz)
    }

    fn draft_voltage_offset(&self, domain: NvidiaClockDomain) -> Option<i32> {
        self.draft
            .borrow()
            .as_ref()
            .and_then(|draft| draft.domains.get(&domain))
            .and_then(|domain| domain.msvdd_offset_uv)
    }

    fn draft_point_offset(&self, domain: NvidiaClockDomain, point: u16) -> Option<i32> {
        self.draft.borrow().as_ref().map(|draft| {
            draft
                .domains
                .get(&domain)
                .and_then(|domain| domain.point_offsets_khz.get(&point))
                .copied()
                .unwrap_or_default()
        })
    }

    fn clamp_selected_point(&self) {
        let max = self
            .selected_domain_snapshot()
            .map_or(0, |domain| domain.points.len().saturating_sub(1) as u16);
        self.selected_point.set(self.selected_point.get().min(max));
    }

    fn sync_adjustments(&self) {
        if self.syncing_adjustments.replace(true) {
            return;
        }
        self.sync_adjustments_inner();
        self.syncing_adjustments.set(false);
    }

    fn sync_adjustments_inner(&self) {
        let (
            Some(xbar_offset_adjustment),
            Some(sys_offset_adjustment),
            Some(nvd_offset_adjustment),
            Some(msvdd_offset_adjustment),
            Some(xbar_msvdd_offset_adjustment),
            Some(sys_msvdd_offset_adjustment),
            Some(nvd_msvdd_offset_adjustment),
            Some(propagation_ratio_adjustment),
        ) = (
            self.xbar_offset_adjustment.as_ref(),
            self.sys_offset_adjustment.as_ref(),
            self.nvd_offset_adjustment.as_ref(),
            self.msvdd_offset_adjustment.as_ref(),
            self.xbar_msvdd_offset_adjustment.as_ref(),
            self.sys_msvdd_offset_adjustment.as_ref(),
            self.nvd_msvdd_offset_adjustment.as_ref(),
            self.propagation_ratio_adjustment.as_ref(),
        )
        else {
            return;
        };
        self.sync_domain_offset_adjustment(NvidiaClockDomain::Xbar, xbar_offset_adjustment);
        self.sync_domain_offset_adjustment(NvidiaClockDomain::Sys, sys_offset_adjustment);
        self.sync_domain_offset_adjustment(NvidiaClockDomain::Nvd, nvd_offset_adjustment);
        if let Some((min, max)) = self.msvdd_range() {
            msvdd_offset_adjustment.set_lower(f64::from(min) / 1000.0);
            msvdd_offset_adjustment.set_upper(f64::from(max) / 1000.0);
        }
        if let Some(value) = self.composite_msvdd_value() {
            msvdd_offset_adjustment.set_value(f64::from(value) / 1000.0);
        }
        self.sync_msvdd_domain_adjustment(NvidiaClockDomain::Xbar, xbar_msvdd_offset_adjustment);
        self.sync_msvdd_domain_adjustment(NvidiaClockDomain::Sys, sys_msvdd_offset_adjustment);
        self.sync_msvdd_domain_adjustment(NvidiaClockDomain::Nvd, nvd_msvdd_offset_adjustment);
        if let Some(value) = self.draft_propagation_ratio() {
            propagation_ratio_adjustment.set_value(u16_16_to_ratio(value));
        }
        if let Some(propagation) = self
            .info
            .borrow()
            .as_ref()
            .and_then(|info| info.gpc_to_xbar_propagation.as_ref())
            && let (Some(min), Some(max)) = (
                propagation.validated_min_ratio_u16_16,
                propagation.validated_max_ratio_u16_16,
            )
        {
            propagation_ratio_adjustment.set_lower(u16_16_to_ratio(min));
            propagation_ratio_adjustment.set_upper(u16_16_to_ratio(max));
        }
    }

    fn sync_domain_offset_adjustment(
        &self,
        selected: NvidiaClockDomain,
        adjustment: &gtk::Adjustment,
    ) {
        let info = self.info.borrow();
        let Some(domain) = info
            .as_ref()
            .and_then(|info| info.domains.iter().find(|domain| domain.domain == selected))
        else {
            return;
        };
        if let (Some(min), Some(max)) = (domain.clock_offset_min_khz, domain.clock_offset_max_khz) {
            let (min, max) = if selected == NvidiaClockDomain::Nvd {
                let Some(validated_min) = domain.clock_offset_validated_min_khz else {
                    return;
                };
                let Some(validated_max) = domain.clock_offset_validated_max_khz else {
                    return;
                };
                (min.max(validated_min), max.min(validated_max))
            } else {
                (min, max)
            };
            adjustment.set_lower(f64::from(min) / 1000.0);
            adjustment.set_upper(f64::from(max) / 1000.0);
        }
        if let Some(value) = self.draft_domain_offset(selected) {
            adjustment.set_value(f64::from(value) / 1000.0);
        }
    }

    fn sync_msvdd_domain_adjustment(
        &self,
        selected: NvidiaClockDomain,
        adjustment: &gtk::Adjustment,
    ) {
        if let Some((min, max)) = self.msvdd_domain_range(selected) {
            adjustment.set_lower(f64::from(min) / 1000.0);
            adjustment.set_upper(f64::from(max) / 1000.0);
        }
        if let Some(value) = self.draft_voltage_offset(selected) {
            adjustment.set_value(f64::from(value) / 1000.0);
        }
    }

    fn msvdd_range(&self) -> Option<(i32, i32)> {
        let info = self.info.borrow();
        let mut lower = i32::MIN;
        let mut upper = i32::MAX;
        for selected in [
            NvidiaClockDomain::Xbar,
            NvidiaClockDomain::Sys,
            NvidiaClockDomain::Nvd,
        ] {
            let domain = info
                .as_ref()?
                .domains
                .iter()
                .find(|domain| domain.domain == selected)?;
            lower = lower.max(domain.voltage_offset_validated_min_uv?);
            upper = upper.min(domain.voltage_offset_validated_max_uv?);
        }
        (lower <= upper).then_some((lower, upper))
    }

    fn msvdd_domain_range(&self, selected: NvidiaClockDomain) -> Option<(i32, i32)> {
        if !matches!(
            selected,
            NvidiaClockDomain::Xbar | NvidiaClockDomain::Sys | NvidiaClockDomain::Nvd
        ) {
            return None;
        }
        let info = self.info.borrow();
        let domain = info
            .as_ref()?
            .domains
            .iter()
            .find(|domain| domain.domain == selected)?;
        let min = domain.voltage_offset_validated_min_uv?;
        let max = domain.voltage_offset_validated_max_uv?;
        (min <= max).then_some((min, max))
    }

    fn composite_msvdd_value(&self) -> Option<i32> {
        match self.draft.borrow().as_ref()?.composite_msvdd_offset()? {
            CompositeOffsetState::Common(value) => Some(value),
            CompositeOffsetState::Mixed => None,
        }
    }

    fn draft_propagation_ratio(&self) -> Option<u32> {
        self.draft.borrow().as_ref()?.gpc_to_xbar_ratio_u16_16
    }

    fn domain_visible(&self, domain: NvidiaClockDomain) -> bool {
        match domain {
            NvidiaClockDomain::Xbar => self.show_xbar.get(),
            NvidiaClockDomain::Sys => self.show_sys.get(),
            NvidiaClockDomain::Nvd => self.show_nvd.get(),
            NvidiaClockDomain::Gpc => false,
        }
    }

    fn visible_domains(&self) -> Vec<NvidiaVfDomain> {
        self.info
            .borrow()
            .as_ref()
            .map(|info| {
                info.domains
                    .iter()
                    .filter(|domain| self.domain_visible(domain.domain))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn contract_text(&self) -> String {
        let Some(info) = self.info.borrow().as_ref().cloned() else {
            return fl!(I18N, "msvdd-vf-unavailable");
        };
        let state = match info.contract.state {
            NvidiaPrivateApiState::Verified => fl!(I18N, "msvdd-vf-contract-verified"),
            NvidiaPrivateApiState::ReadOnlyQuarantined => {
                fl!(I18N, "msvdd-vf-contract-quarantined")
            }
            NvidiaPrivateApiState::Unsupported => fl!(I18N, "msvdd-vf-contract-unsupported"),
        };
        let age_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .saturating_sub(u128::from(info.read_timestamp_ms));
        let draft = if self.draft_dirty.get() {
            fl!(I18N, "msvdd-vf-draft-modified")
        } else {
            fl!(I18N, "msvdd-vf-draft-runtime")
        };
        let unknown = fl!(I18N, "msvdd-vf-value-unknown");
        // A verified contract normally has no failure reason. Rendering the
        // generic "no reason reported" fallback there makes a healthy state
        // look like an unexplained error; reserve the second line for an
        // actual driver/contract reason.
        let reason = info.contract.reason.clone().unwrap_or_default();
        fl!(
            I18N,
            "msvdd-vf-contract-summary",
            state = state,
            age = age_ms.to_string(),
            draft = draft,
            driver = info.contract.driver_version.as_deref().unwrap_or(&unknown),
            vbios = info.contract.vbios_version.as_deref().unwrap_or(&unknown),
            reason = reason,
        )
    }

    fn selected_domain_text(&self) -> String {
        let Some(domain) = self.selected_domain_snapshot() else {
            return fl!(I18N, "msvdd-vf-unavailable");
        };
        let summary = fl!(
            I18N,
            "msvdd-vf-domain-summary",
            domain = domain_name(domain.domain),
            factory = format!(
                "{:+}",
                domain.factory_clock_offset_khz.unwrap_or_default() as f64 / 1000.0
            ),
            runtime = format!(
                "{:+}",
                domain.clock_offset_khz.unwrap_or_default() as f64 / 1000.0
            ),
            physical = domain.measured_clock_khz.map_or_else(
                || fl!(I18N, "msvdd-vf-value-unavailable"),
                |value| format!("{} MHz", f64::from(value) / 1000.0),
            ),
            min = format!(
                "{}",
                domain.clock_offset_min_khz.unwrap_or_default() as f64 / 1000.0
            ),
            max = format!(
                "{}",
                domain.clock_offset_max_khz.unwrap_or_default() as f64 / 1000.0
            ),
            local = format!(
                "{:+}",
                self.draft_domain_offset(domain.domain).unwrap_or_default() as f64 / 1000.0
            ),
        );
        let frequency_status = domain.frequency_status.map_or_else(
            || {
                let reason = self
                    .info
                    .borrow()
                    .as_ref()
                    .and_then(|info| info.frequency_domain_status_error.clone())
                    .unwrap_or_else(|| fl!(I18N, "msvdd-vf-no-reason"));
                fl!(
                    I18N,
                    "msvdd-vf-frequency-status-unavailable",
                    reason = reason,
                )
            },
            |status| {
                fl!(
                    I18N,
                    "msvdd-vf-frequency-status",
                    target = format!("{:.3}", f64::from(status.target_khz) / 1000.0),
                    actual = format!("{:.3}", f64::from(status.actual_khz) / 1000.0),
                    source = format!("0x{:08x}", status.clock_source),
                    flags = format!("0x{:08x}", status.flags),
                )
            },
        );
        format!("{summary}\n{frequency_status}")
    }

    fn msvdd_range_text(&self) -> String {
        match (self.msvdd_range(), self.draft.borrow().as_ref()) {
            (Some((min, max)), Some(draft)) => fl!(
                I18N,
                "msvdd-vf-msvdd-summary",
                value = match draft.composite_msvdd_offset() {
                    Some(CompositeOffsetState::Common(value)) => {
                        format!("{:+} mV", value as f64 / 1000.0)
                    }
                    Some(CompositeOffsetState::Mixed) => fl!(I18N, "msvdd-vf-value-mixed"),
                    None => fl!(I18N, "msvdd-vf-value-unavailable"),
                },
                min = format!("{:+}", min as f64 / 1000.0),
                max = format!("{:+}", max as f64 / 1000.0),
            ),
            _ => fl!(I18N, "msvdd-vf-msvdd-range-unavailable"),
        }
    }

    fn msvdd_status_text(&self) -> String {
        let info = self.info.borrow();
        let Some(info) = info.as_ref() else {
            return fl!(I18N, "msvdd-vf-unavailable");
        };
        let Some(rail) = info.voltage_rails.iter().find(|rail| rail.rail == 1) else {
            let reason = info
                .voltage_rail_status_error
                .clone()
                .unwrap_or_else(|| fl!(I18N, "msvdd-vf-no-reason"));
            return fl!(I18N, "msvdd-vf-msvdd-status-unavailable", reason = reason,);
        };
        fl!(
            I18N,
            "msvdd-vf-msvdd-status",
            target = format!("{:.3}", f64::from(rail.current_target_uv) / 1000.0),
            default = format!("{:.3}", f64::from(rail.current_default_uv) / 1000.0),
            sensed = rail.sensed_uv.map_or_else(
                || fl!(I18N, "msvdd-vf-value-unavailable"),
                |value| format!("{:.3} mV", f64::from(value) / 1000.0),
            ),
            vmin = format!("{:.3}", f64::from(rail.vmin_limit_uv) / 1000.0),
            reliability = format!("{:.3}", f64::from(rail.reliability_limit_uv) / 1000.0),
            maximum = format!("{:.3}", f64::from(rail.maximum_limit_uv) / 1000.0),
        )
    }

    fn offsets_text(&self) -> String {
        let Some(info) = self.info.borrow().as_ref().cloned() else {
            return String::new();
        };
        let mut rows = vec![fl!(I18N, "msvdd-vf-offset-explanation")];
        for domain in info
            .domains
            .iter()
            .filter(|domain| domain.domain != NvidiaClockDomain::Gpc)
        {
            let total_freq = value_range(
                domain
                    .points
                    .iter()
                    .map(|point| point.total_freq_offset_khz),
            );
            let total_voltage = value_range(
                domain
                    .points
                    .iter()
                    .map(|point| point.total_voltage_offset_uv),
            );
            rows.push(fl!(
                I18N,
                "msvdd-vf-offset-row",
                domain = domain_name(domain.domain),
                factory = optional_signed(domain.factory_clock_offset_khz),
                runtime_domain = optional_signed(domain.clock_offset_khz),
                draft_domain = optional_signed(self.draft_domain_offset(domain.domain)),
                runtime_voltage = optional_signed(domain.voltage_offset_uv),
                draft_voltage = optional_signed(self.draft_voltage_offset(domain.domain)),
                point = value_range(
                    domain
                        .points
                        .iter()
                        .map(|point| point.control_freq_offset_khz)
                ),
                total_freq = total_freq,
                total_voltage = total_voltage,
            ));
        }
        rows.join("\n")
    }

    fn propagation_text(&self) -> String {
        let info = self.info.borrow();
        let Some(snapshot) = info.as_ref() else {
            return fl!(I18N, "msvdd-vf-unavailable");
        };
        let Some(propagation) = snapshot.gpc_to_xbar_propagation.as_ref() else {
            return fl!(I18N, "msvdd-vf-unavailable");
        };
        let runtime_ratio = u16_16_to_ratio(propagation.ratio_u16_16);
        let draft_ratio = self.draft_propagation_ratio();
        let measured = |selected| {
            snapshot
                .domains
                .iter()
                .find(|domain| domain.domain == selected)
                .and_then(|domain| domain.measured_clock_khz)
        };
        let gpc_measured = measured(NvidiaClockDomain::Gpc);
        let xbar_measured = measured(NvidiaClockDomain::Xbar);
        let format_clock = |clock: Option<u32>| {
            clock.map_or_else(
                || fl!(I18N, "msvdd-vf-value-unavailable"),
                |clock| format!("{:.3} MHz", f64::from(clock) / 1000.0),
            )
        };
        let format_candidate = |ratio| {
            gpc_measured.map_or_else(
                || fl!(I18N, "msvdd-vf-value-unavailable"),
                |gpc| {
                    format!(
                        "{:.3} MHz",
                        propagation_candidate_khz(gpc, ratio) as f64 / 1000.0
                    )
                },
            )
        };
        let override_mode = propagation.override_topology_id.map_or_else(
            || fl!(I18N, "msvdd-vf-propagation-auto"),
            |id| fl!(I18N, "msvdd-vf-propagation-override", id = id),
        );
        fl!(
            I18N,
            "msvdd-vf-propagation-summary",
            topology = propagation.topology_id,
            index = propagation.topology_index,
            mode = override_mode,
            relation = propagation.relation_index,
            relation_type = propagation.relation_type,
            runtime_raw = format!("0x{:08x}", propagation.ratio_u16_16),
            runtime_ratio = format!("{runtime_ratio:.9}"),
            local = draft_ratio.map_or_else(
                || fl!(I18N, "msvdd-vf-value-unavailable"),
                |raw| format!("0x{raw:08x} = {:.9}", u16_16_to_ratio(raw)),
            ),
            gpc = format_clock(gpc_measured),
            xbar = format_clock(xbar_measured),
            runtime_candidate = format_candidate(propagation.ratio_u16_16),
            draft_candidate = draft_ratio
                .map_or_else(|| fl!(I18N, "msvdd-vf-value-unavailable"), format_candidate,),
        )
    }

    fn propagation_raw_text(&self) -> String {
        self.draft_propagation_ratio().map_or_else(
            || fl!(I18N, "msvdd-vf-value-unavailable"),
            |raw| format!("0x{raw:08x}"),
        )
    }

    fn raw_request(&self, domain: &NvidiaVfDomain) -> Option<Vec<(i64, i64)>> {
        let runtime_domain_offset = i64::from(domain.clock_offset_khz?);
        let draft_domain_offset = i64::from(self.draft_domain_offset(domain.domain)?);
        let voltage_delta = i64::from(self.draft_voltage_offset(domain.domain)?)
            - i64::from(domain.voltage_offset_uv?);
        Some(
            domain
                .points
                .iter()
                .map(|point| {
                    let runtime_point_offset = i64::from(point.control_freq_offset_khz);
                    let draft_point_offset = i64::from(
                        self.draft_point_offset(domain.domain, point.index)
                            .unwrap_or_default(),
                    );
                    let desired_total_offset = i64::from(point.total_freq_offset_khz)
                        - runtime_domain_offset
                        - runtime_point_offset
                        + draft_domain_offset
                        + draft_point_offset;
                    (
                        i64::from(point.effective_voltage_uv) + voltage_delta,
                        i64::from(point.source_base_freq_khz) + desired_total_offset,
                    )
                })
                .collect(),
        )
    }

    fn composed_request(&self, domain: &NvidiaVfDomain) -> Option<Vec<(i64, i64)>> {
        let mut curve = self.raw_request(domain)?;
        for index in 1..curve.len() {
            curve[index].1 = curve[index].1.max(curve[index - 1].1);
        }
        for index in (0..curve.len().saturating_sub(1)).rev() {
            curve[index].1 = curve[index]
                .1
                .max(curve[index + 1].1 - OBSERVED_MAX_ADJACENT_RISE_KHZ);
        }
        Some(curve)
    }

    fn visible_point_bounds(&self, len: usize) -> (usize, usize) {
        let start_percent = self
            .visible_range_start
            .as_ref()
            .map_or(30.0, gtk::Adjustment::value);
        let end_percent = self
            .visible_range_end
            .as_ref()
            .map_or(100.0, gtk::Adjustment::value);
        let start = (len as f64 * (start_percent / 100.0)) as usize;
        let end = (len as f64 * (end_percent / 100.0)) as usize;
        let start = start.min(len);
        let end = end.min(len);
        (cmp::min(start, end), cmp::max(start, end))
    }

    fn selected_voltage_range(&self) -> Option<(i64, i64)> {
        match (
            self.selected_range_start.get(),
            self.selected_range_end.get(),
        ) {
            (Some(start), Some(end)) => Some((cmp::min(start, end), cmp::max(start, end))),
            (Some(start), None) => {
                let end = self
                    .hovered_coords
                    .get()
                    .map(|(voltage, _)| voltage)
                    .unwrap_or(start);
                Some((cmp::min(start, end), cmp::max(start, end)))
            }
            _ => None,
        }
    }

    fn clear_selection(&self) {
        self.selected_range_start.take();
        self.selected_range_end.take();
    }

    fn request_points(&self, domain: &NvidiaVfDomain) -> Option<Vec<(u16, i64, i64)>> {
        Some(
            domain
                .points
                .iter()
                .zip(self.raw_request(domain)?)
                .map(|(point, (voltage_uv, freq_khz))| {
                    (
                        point.index,
                        voltage_uv.div_euclid(1000),
                        freq_khz.div_euclid(1000),
                    )
                })
                .collect(),
        )
    }

    fn set_draft_point_offset_clamped(
        &self,
        domain: &NvidiaVfDomain,
        point: u16,
        desired_khz: i64,
    ) -> bool {
        let Some((min, max)) = self.point_offset_range(domain, point) else {
            return false;
        };
        let desired = desired_khz.clamp(min, max) as i32;
        if self.draft_point_offset(domain.domain, point) == Some(desired) {
            return false;
        }
        let mut draft = self.draft.borrow_mut();
        let Some(draft) = draft.as_mut() else {
            return false;
        };
        draft
            .domains
            .entry(domain.domain)
            .or_default()
            .point_offsets_khz
            .insert(point, desired);
        true
    }

    fn point_offset_range(&self, domain: &NvidiaVfDomain, point: u16) -> Option<(i64, i64)> {
        let native = domain
            .points
            .iter()
            .find(|candidate| candidate.index == point)?;
        let runtime_domain_offset = i64::from(domain.clock_offset_khz?);
        let draft_domain_offset = i64::from(self.draft_domain_offset(domain.domain)?);
        let raw_without_point_control = i64::from(native.source_base_freq_khz)
            + i64::from(native.total_freq_offset_khz)
            - runtime_domain_offset
            - i64::from(native.control_freq_offset_khz)
            + draft_domain_offset;
        let lower =
            i64::from(domain.point_offset_validated_min_khz?).max(-raw_without_point_control);
        let upper = i64::from(domain.point_offset_validated_max_khz?)
            .min(i64::from(u32::MAX) - raw_without_point_control);
        (lower <= upper).then_some((lower, upper))
    }

    fn flatten_from(&self, base_point: u16, selection_only: bool) {
        if !self.point_editing_enabled() {
            return;
        }
        let Some(domain) = self.selected_domain_snapshot() else {
            return;
        };
        let Some(request) = self.request_points(&domain) else {
            return;
        };
        let Some(base_position) = request
            .iter()
            .position(|(point, _, _)| *point == base_point)
        else {
            return;
        };
        let target_freq = request[base_position].2;
        let selected_range = self.selected_voltage_range();
        let (visible_start, visible_end) = self.visible_point_bounds(request.len());
        let mut changed = false;
        for (position, (point, voltage, current_freq)) in request.iter().copied().enumerate() {
            if position < visible_start || position >= visible_end {
                continue;
            }
            let included = if selection_only {
                selected_range.is_some_and(|(start, end)| start < voltage && voltage < end)
            } else {
                position >= base_position
            };
            if !included {
                continue;
            }
            let current_offset = i64::from(
                self.draft_point_offset(domain.domain, point)
                    .unwrap_or_default(),
            );
            let desired = current_offset + (target_freq - current_freq) * 1000;
            changed |= self.set_draft_point_offset_clamped(&domain, point, desired);
        }
        if changed {
            self.mark_draft_changed();
        }
    }

    fn draw_propagation_chart(
        &self,
        ctx: &cairo::Context,
        width: i32,
        height: i32,
        colors: PlotColorScheme,
    ) {
        if width <= 0 || height <= 0 {
            return;
        }
        let info = self.info.borrow();
        let Some(info) = info.as_ref() else {
            return;
        };
        let Some(propagation) = info.gpc_to_xbar_propagation.as_ref() else {
            return;
        };
        let Some(gpc) = info
            .domains
            .iter()
            .find(|domain| domain.domain == NvidiaClockDomain::Gpc)
        else {
            return;
        };
        let (start, end) = self.visible_point_bounds(gpc.points.len());
        if start >= end {
            return;
        }
        let runtime_ratio = propagation.ratio_u16_16;
        let draft_ratio = self.draft_propagation_ratio().unwrap_or(runtime_ratio);
        let runtime: Vec<_> = gpc.points[start..end]
            .iter()
            .map(|point| {
                (
                    i64::from(point.effective_freq_khz) / 1000,
                    i64::from(propagation_candidate_khz(
                        point.effective_freq_khz,
                        runtime_ratio,
                    )) / 1000,
                )
            })
            .collect();
        let draft: Vec<_> = gpc.points[start..end]
            .iter()
            .map(|point| {
                (
                    i64::from(point.effective_freq_khz) / 1000,
                    i64::from(propagation_candidate_khz(
                        point.effective_freq_khz,
                        draft_ratio,
                    )) / 1000,
                )
            })
            .collect();
        let physical = gpc.measured_clock_khz.zip(
            info.domains
                .iter()
                .find(|domain| domain.domain == NvidiaClockDomain::Xbar)
                .and_then(|domain| domain.measured_clock_khz),
        );
        let mut coords = runtime.clone();
        coords.extend(draft.iter().copied());
        if let Some((gpc_khz, xbar_khz)) = physical {
            coords.push((i64::from(gpc_khz) / 1000, i64::from(xbar_khz) / 1000));
        }
        let Some(min_x) = coords.iter().map(|point| point.0).min() else {
            return;
        };
        let Some(max_x) = coords.iter().map(|point| point.0).max() else {
            return;
        };
        let Some(min_y) = coords.iter().map(|point| point.1).min() else {
            return;
        };
        let Some(max_y) = coords.iter().map(|point| point.1).max() else {
            return;
        };
        let x_padding = ((max_x - min_x) / 20).max(25);
        let y_padding = ((max_y - min_y) / 20).max(25);
        let backend = CairoBackend::new(ctx, (width as u32, height as u32)).unwrap();
        let root = backend.into_drawing_area();
        root.fill(&colors.background).unwrap();
        let mut chart = ChartBuilder::on(&root)
            .x_label_area_size(42)
            .y_label_area_size(90)
            .margin(24)
            .build_cartesian_2d(
                min_x.saturating_sub(x_padding)..max_x.saturating_add(x_padding).max(min_x + 1),
                min_y.saturating_sub(y_padding)..max_y.saturating_add(y_padding).max(min_y + 1),
            )
            .unwrap();
        chart
            .configure_mesh()
            .axis_style(colors.border_secondary)
            .bold_line_style(colors.border)
            .x_label_style(("sans-serif", 12, &colors.text))
            .y_label_style(("sans-serif", 12, &colors.text))
            .x_desc(fl!(I18N, "msvdd-vf-propagation-gpc-axis"))
            .y_desc(fl!(I18N, "msvdd-vf-propagation-xbar-axis"))
            .draw()
            .unwrap();

        let runtime_color = colors.text.mix(0.55);
        chart
            .draw_series(LineSeries::new(
                runtime,
                ShapeStyle::from(&runtime_color).stroke_width(2),
            ))
            .unwrap()
            .label(fl!(I18N, "msvdd-vf-propagation-runtime-line"))
            .legend(move |(x, y)| {
                Rectangle::new([(x - 15, y + 2), (x, y - 1)], runtime_color.filled())
            });
        if draft_ratio != runtime_ratio {
            let draft_color = colors.accent_bg;
            chart
                .draw_series(LineSeries::new(
                    draft,
                    ShapeStyle::from(&draft_color).stroke_width(3),
                ))
                .unwrap()
                .label(fl!(I18N, "msvdd-vf-propagation-draft-line"))
                .legend(move |(x, y)| {
                    Rectangle::new([(x - 15, y + 2), (x, y - 1)], draft_color.filled())
                });
        }
        if let Some((gpc_khz, xbar_khz)) = physical {
            let physical_color = colors.warning;
            chart
                .draw_series(std::iter::once(Circle::new(
                    (i64::from(gpc_khz) / 1000, i64::from(xbar_khz) / 1000),
                    5,
                    physical_color.filled(),
                )))
                .unwrap()
                .label(fl!(I18N, "msvdd-vf-propagation-physical-point"))
                .legend(move |(x, y)| Circle::new((x - 7, y), 4, physical_color.filled()));
        }
        chart
            .configure_series_labels()
            .position(SeriesLabelPosition::UpperLeft)
            .label_font(("sans-serif", 12, &colors.text))
            .background_style(colors.background.mix(0.75))
            .draw()
            .unwrap();
        root.present().unwrap();
    }

    fn draw_chart(&self, ctx: &cairo::Context, width: i32, height: i32, colors: PlotColorScheme) {
        let domains = self.visible_domains();
        let msvdd_target_mv = self
            .info
            .borrow()
            .as_ref()
            .and_then(|info| info.voltage_rails.iter().find(|rail| rail.rail == 1))
            .map(|rail| i64::from(rail.current_target_uv).div_euclid(1000));
        let plotted: Vec<_> = domains
            .iter()
            .filter_map(|domain| {
                let raw_request = self.raw_request(domain)?;
                let resolved_request = self.composed_request(domain)?;
                let (start, end) = self.visible_point_bounds(domain.points.len());
                (start < end).then_some((domain, raw_request, resolved_request, start, end))
            })
            .collect();
        let mut coords: Vec<_> = plotted
            .iter()
            .flat_map(|(domain, raw_request, resolved_request, start, end)| {
                domain.points[*start..*end]
                    .iter()
                    .zip(&raw_request[*start..*end])
                    .zip(&resolved_request[*start..*end])
                    .flat_map(|((point, raw_request), resolved_request)| {
                        [
                            (
                                i64::from(point.source_voltage_uv).div_euclid(1000),
                                i64::from(point.source_base_freq_khz).div_euclid(1000),
                            ),
                            (
                                i64::from(point.effective_voltage_uv).div_euclid(1000),
                                i64::from(point.effective_freq_khz).div_euclid(1000),
                            ),
                            (
                                raw_request.0.div_euclid(1000),
                                raw_request.1.div_euclid(1000),
                            ),
                            (
                                resolved_request.0.div_euclid(1000),
                                resolved_request.1.div_euclid(1000),
                            ),
                        ]
                    })
            })
            .collect();
        if let Some(voltage) = msvdd_target_mv {
            for (domain, _, _, _, _) in &plotted {
                if let Some(status) = domain.frequency_status {
                    coords.push((voltage, i64::from(status.target_khz).div_euclid(1000)));
                    coords.push((voltage, i64::from(status.actual_khz).div_euclid(1000)));
                }
                if let Some(measured) = domain.measured_clock_khz {
                    coords.push((voltage, i64::from(measured).div_euclid(1000)));
                }
            }
        }
        let Some(min_voltage) = coords.iter().map(|(voltage, _)| *voltage).min() else {
            return;
        };
        let Some(max_voltage) = coords.iter().map(|(voltage, _)| *voltage).max() else {
            return;
        };
        let Some(min_freq) = coords.iter().map(|(_, freq)| *freq).min() else {
            return;
        };
        let Some(max_freq) = coords.iter().map(|(_, freq)| *freq).max() else {
            return;
        };

        let backend = CairoBackend::new(ctx, (width as u32, height as u32)).unwrap();
        let root = backend.into_drawing_area();
        root.fill(&colors.background).unwrap();
        let x_end = max_voltage.max(min_voltage + 1);
        let computed_y_spec = (
            min_freq.saturating_sub(MIN_VISIBLE_FREQ_RANGE_PADDING_MHZ),
            max_freq
                .saturating_add(MIN_VISIBLE_FREQ_RANGE_PADDING_MHZ)
                .max(min_freq + 1),
        );
        let (y_start, y_end) = if self.dragging_point.get().is_some() {
            self.cached_y_spec.get().unwrap_or_else(|| {
                self.cached_y_spec.set(Some(computed_y_spec));
                computed_y_spec
            })
        } else {
            computed_y_spec
        };
        let mut chart = ChartBuilder::on(&root)
            .x_label_area_size(45)
            .y_label_area_size(110)
            .margin(50)
            .margin_bottom(20)
            .build_cartesian_2d(min_voltage..x_end, y_start..y_end)
            .unwrap();
        chart
            .configure_mesh()
            .axis_style(colors.border_secondary)
            .bold_line_style(colors.border)
            .x_label_formatter(&|voltage| format!("{voltage} mV"))
            .y_label_formatter(&|clock| format!("{clock} MHz"))
            .x_label_style(("sans-serif", 14, &colors.text))
            .y_label_style(("sans-serif", 14, &colors.text))
            .x_desc(fl!(I18N, "voltage"))
            .y_desc(fl!(I18N, "frequency"))
            .draw()
            .unwrap();

        for (domain, raw_request, resolved_request, start, end) in &plotted {
            let (name, color) = match domain.domain {
                NvidiaClockDomain::Xbar => ("XBAR", colors.accent_bg),
                NvidiaClockDomain::Sys => ("SYS", colors.warning),
                NvidiaClockDomain::Nvd => ("NVD", colors.error),
                NvidiaClockDomain::Gpc => continue,
            };
            let base_color = color.mix(0.28);
            chart
                .draw_series(DashedLineSeries::new(
                    domain.points[*start..*end].iter().map(|point| {
                        (
                            i64::from(point.source_voltage_uv) / 1000,
                            i64::from(point.source_base_freq_khz) / 1000,
                        )
                    }),
                    5,
                    4,
                    ShapeStyle::from(&base_color).stroke_width(1),
                ))
                .unwrap()
                .label(format!(
                    "{name} {}",
                    fl!(I18N, "msvdd-vf-legend-source-base")
                ))
                .legend(move |(x, y)| {
                    Rectangle::new([(x - 15, y + 2), (x, y - 1)], base_color.filled())
                });
            let runtime: Vec<_> = domain.points[*start..*end]
                .iter()
                .map(|point| {
                    (
                        i64::from(point.effective_voltage_uv) / 1000,
                        i64::from(point.effective_freq_khz) / 1000,
                    )
                })
                .collect();
            let raw_requested: Vec<_> = raw_request[*start..*end]
                .iter()
                .map(|(voltage, freq)| (voltage / 1000, freq / 1000))
                .collect();
            let resolved_requested: Vec<_> = resolved_request[*start..*end]
                .iter()
                .map(|(voltage, freq)| (voltage / 1000, freq / 1000))
                .collect();
            let resolved_matches_runtime = runtime == resolved_requested;
            if !resolved_matches_runtime {
                let runtime_color = color.mix(0.45);
                chart
                    .draw_series(LineSeries::new(
                        runtime,
                        ShapeStyle::from(&runtime_color).stroke_width(1),
                    ))
                    .unwrap()
                    .label(format!("{name} {}", fl!(I18N, "msvdd-vf-legend-runtime")))
                    .legend(move |(x, y)| {
                        Rectangle::new([(x - 15, y + 2), (x, y - 1)], runtime_color.filled())
                    });
            }
            if raw_requested != resolved_requested {
                let raw_color = color.mix(0.7);
                chart
                    .draw_series(DashedLineSeries::new(
                        raw_requested,
                        9,
                        4,
                        ShapeStyle::from(&raw_color).stroke_width(1),
                    ))
                    .unwrap()
                    .label(format!(
                        "{name} {}",
                        fl!(I18N, "msvdd-vf-legend-raw-control")
                    ))
                    .legend(move |(x, y)| {
                        Rectangle::new([(x - 15, y + 2), (x, y - 1)], raw_color.filled())
                    });
            }
            chart
                .draw_series(LineSeries::new(
                    resolved_requested,
                    ShapeStyle::from(&color).stroke_width(2),
                ))
                .unwrap()
                .label(format!(
                    "{name} {}",
                    if resolved_matches_runtime {
                        fl!(I18N, "msvdd-vf-legend-runtime")
                    } else {
                        fl!(I18N, "msvdd-vf-legend-constraint-preview")
                    }
                ))
                .legend(move |(x, y)| {
                    Rectangle::new([(x - 15, y + 2), (x, y - 1)], color.filled())
                });
            if let (Some(voltage), Some(status)) = (msvdd_target_mv, domain.frequency_status) {
                let target = (voltage, i64::from(status.target_khz).div_euclid(1000));
                let actual = (voltage, i64::from(status.actual_khz).div_euclid(1000));
                let target_style = ShapeStyle::from(&color).stroke_width(2);
                chart
                    .draw_series(std::iter::once(Circle::new(target, 7, target_style)))
                    .unwrap()
                    .label(format!(
                        "{name} {}",
                        fl!(I18N, "msvdd-vf-legend-frequency-target")
                    ))
                    .legend(move |(x, y)| Circle::new((x - 7, y), 6, target_style));
                chart
                    .draw_series(std::iter::once(Circle::new(actual, 4, color.filled())))
                    .unwrap()
                    .label(format!(
                        "{name} {}",
                        fl!(I18N, "msvdd-vf-legend-frequency-actual")
                    ))
                    .legend(move |(x, y)| Circle::new((x - 7, y), 4, color.filled()));
            }
            if let (Some(voltage), Some(measured)) = (msvdd_target_mv, domain.measured_clock_khz) {
                let physical = (voltage, i64::from(measured).div_euclid(1000));
                let physical_style = ShapeStyle::from(&color).stroke_width(2);
                chart
                    .draw_series(std::iter::once(Cross::new(physical, 7, physical_style)))
                    .unwrap()
                    .label(format!(
                        "{name} {}",
                        fl!(I18N, "msvdd-vf-legend-frequency-physical")
                    ))
                    .legend(move |(x, y)| Cross::new((x - 7, y), 6, physical_style));
            }
        }

        let selected_domain = self
            .domain_visible(self.edit_domain.get())
            .then(|| self.selected_domain_snapshot())
            .flatten();
        let selected_request = selected_domain
            .as_ref()
            .and_then(|domain| self.request_points(domain))
            .unwrap_or_default();
        let selected_visible = selected_domain.as_ref().map_or((0, 0), |domain| {
            self.visible_point_bounds(domain.points.len())
        });
        let selected_points = &selected_request[selected_visible.0.min(selected_request.len())
            ..selected_visible.1.min(selected_request.len())];

        if !self.point_editing_enabled() {
            self.clear_selection();
        }
        if let Some((start, end)) = self.selected_voltage_range() {
            chart
                .draw_series(AreaSeries::new(
                    [(start, y_end), (end, y_end)],
                    y_start,
                    colors.text.mix(0.1),
                ))
                .unwrap();
        }

        let hovered_point = self
            .dragging_point
            .get()
            .or_else(|| self.hovered_point.get());
        let selected_color = match self.edit_domain.get() {
            NvidiaClockDomain::Xbar => colors.accent_bg,
            NvidiaClockDomain::Sys => colors.warning,
            NvidiaClockDomain::Nvd => colors.error,
            NvidiaClockDomain::Gpc => colors.text,
        };
        chart
            .draw_series(PointSeries::of_element(
                selected_points.iter().copied(),
                3,
                ShapeStyle::from(&selected_color).filled(),
                &|(point, voltage, freq), mut size, mut style| {
                    let mut text = String::new();
                    if hovered_point == Some(point) {
                        style.color = colors.text.to_rgba();
                        size *= 2;
                        let offset = self
                            .draft_point_offset(self.edit_domain.get(), point)
                            .unwrap_or_default() as f64
                            / 1000.0;
                        write!(
                            text,
                            "{} #{point}: {freq} MHz ({offset:+.3} MHz) @ {voltage} mV",
                            domain_name(self.edit_domain.get())
                        )
                        .unwrap();
                    }
                    let text_style = TextStyle {
                        font: ("sans-serif", 15).into(),
                        color: colors.text.to_backend_color(),
                        pos: Pos::default(),
                    };
                    EmptyElement::at((voltage, freq))
                        + Circle::new((0, 0), size, style)
                        + Text::new(text, (-260, -15), text_style)
                },
            ))
            .unwrap();

        chart
            .configure_series_labels()
            .position(SeriesLabelPosition::UpperLeft)
            .margin(12)
            .label_font(("sans-serif", 13, &colors.text))
            .background_style(colors.background.mix(0.75))
            .draw()
            .unwrap();

        let translate = chart.into_coord_trans();
        let hovered_coords = self
            .cursor_position
            .get()
            .and_then(|(x, y)| translate((x as i32, y as i32)));
        self.hovered_coords.set(hovered_coords);
        let voltage_margin = ((x_end - min_voltage) as f64 * POINT_VOLTAGE_HOVER_MARGIN)
            .round()
            .max(1.0) as i64;
        let freq_margin = ((y_end - y_start) as f64 * POINT_FREQ_HOVER_MARGIN)
            .round()
            .max(1.0) as i64;
        self.hovered_point
            .set(hovered_coords.and_then(|(voltage, freq)| {
                selected_points
                    .iter()
                    .map(|(point, point_voltage, point_freq)| {
                        (
                            *point,
                            (voltage - point_voltage).abs(),
                            (freq - point_freq).abs(),
                        )
                    })
                    .filter(|(_, voltage_distance, freq_distance)| {
                        *voltage_distance < voltage_margin && *freq_distance < freq_margin
                    })
                    .min_by(|lhs, rhs| lhs.1.cmp(&rhs.1).then_with(|| lhs.2.cmp(&rhs.2)))
                    .map(|(point, _, _)| point)
            }));

        if let (Some(domain), Some(point), Some((_voltage, cursor_freq))) = (
            selected_domain.as_ref(),
            self.dragging_point.get(),
            hovered_coords,
        ) && let Some((_, dragged_voltage, current_freq)) = selected_points
            .iter()
            .find(|(candidate, _, _)| *candidate == point)
            .copied()
        {
            if self
                .selected_voltage_range()
                .is_some_and(|(start, end)| dragged_voltage < start || dragged_voltage > end)
            {
                self.clear_selection();
            }
            let delta_khz = (cursor_freq - current_freq) * 1000;
            if delta_khz != 0 {
                let selected_range = self.selected_voltage_range();
                let shift_all = self
                    .drag_modifiers
                    .get()
                    .contains(gdk::ModifierType::SHIFT_MASK);
                let mut changed = false;
                for (candidate, voltage, _) in selected_points.iter().copied() {
                    let included = shift_all
                        || candidate == point
                        || selected_range
                            .is_some_and(|(start, end)| start < voltage && voltage < end);
                    if !included {
                        continue;
                    }
                    let current_offset = i64::from(
                        self.draft_point_offset(domain.domain, candidate)
                            .unwrap_or_default(),
                    );
                    changed |= self.set_draft_point_offset_clamped(
                        domain,
                        candidate,
                        current_offset + delta_khz,
                    );
                }
                self.drag_changed.set(self.drag_changed.get() || changed);
            }
        }

        root.present().unwrap();
    }
}

fn draft_from_runtime(info: &NvidiaMultiDomainVfInfo) -> Option<BlackwellControlConfiguration> {
    let mut draft = BlackwellControlConfiguration {
        contract_binding: BlackwellContractBinding::from_runtime(&info.contract)?,
        ..Default::default()
    };
    for domain in info
        .domains
        .iter()
        .filter(|domain| domain.domain != NvidiaClockDomain::Gpc)
    {
        let config = draft.domains.entry(domain.domain).or_default();
        config.frequency_offset_khz = domain.clock_offset_khz;
        config.msvdd_offset_uv = domain.voltage_offset_uv;
        config.point_offsets_khz.extend(
            domain
                .points
                .iter()
                .filter(|point| point.control_freq_offset_khz != 0)
                .map(|point| (point.index, point.control_freq_offset_khz)),
        );
    }
    draft.gpc_to_xbar_ratio_u16_16 = info
        .gpc_to_xbar_propagation
        .as_ref()
        .map(|propagation| propagation.ratio_u16_16);
    Some(draft)
}

fn mhz_to_khz(value: f64) -> i32 {
    (value * 1000.0)
        .round()
        .clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

fn mv_to_uv(value: f64) -> i32 {
    mhz_to_khz(value)
}

fn u16_16_to_ratio(raw: u32) -> f64 {
    f64::from(raw) / 65_536.0
}

fn ratio_to_u16_16(value: f64) -> u32 {
    (value * 65_536.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

fn propagation_candidate_khz(gpc_khz: u32, ratio_u16_16: u32) -> u32 {
    let candidate = (u64::from(gpc_khz) * u64::from(ratio_u16_16) + (1 << 15)) >> 16;
    candidate.min(u64::from(u32::MAX)) as u32
}

fn optional_signed(value: Option<i32>) -> String {
    value.map_or_else(
        || fl!(I18N, "msvdd-vf-value-unavailable"),
        |value| format!("{value:+}"),
    )
}

fn domain_name(domain: NvidiaClockDomain) -> &'static str {
    match domain {
        NvidiaClockDomain::Gpc => "GPC",
        NvidiaClockDomain::Xbar => "XBAR",
        NvidiaClockDomain::Sys => "SYS",
        NvidiaClockDomain::Nvd => "NVD",
    }
}

fn value_range(values: impl Iterator<Item = i32>) -> String {
    let Some((min, max)) = values.fold(None::<(i32, i32)>, |range, value| match range {
        Some((min, max)) => Some((min.min(value), max.max(value))),
        None => Some((value, value)),
    }) else {
        return fl!(I18N, "msvdd-vf-value-not-applicable");
    };
    if min == max {
        format!("{min:+}")
    } else {
        format!("{min:+}..{max:+}")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ADJUSTMENT_INPUT_DEBOUNCE, InputDebouncer, MsvddCurveViewer, draft_from_runtime,
        optional_signed, propagation_candidate_khz, ratio_to_u16_16, u16_16_to_ratio, value_range,
    };
    use crate::app::graphs_window::plot::PlotColorScheme;
    use lact_schema::{
        NvidiaClockDomain, NvidiaDomainVfPoint, NvidiaGpcXbarPropagation, NvidiaMultiDomainVfInfo,
        NvidiaPrivateApiContract, NvidiaPrivateApiState, NvidiaVfDomain, NvidiaVoltageRailStatus,
    };
    use std::{cell::RefCell, rc::Rc, time::Duration};

    #[test]
    fn adjustment_input_burst_keeps_only_the_last_value() {
        let context = gtk::glib::MainContext::default();
        let _guard = context.acquire().unwrap();
        let values = Rc::new(RefCell::new(Vec::new()));
        let debouncer = InputDebouncer::default();
        for value in 0..1_000 {
            let values = values.clone();
            debouncer.schedule(move || values.borrow_mut().push(value));
        }

        let main_loop = gtk::glib::MainLoop::new(Some(&context), false);
        let main_loop_clone = main_loop.clone();
        gtk::glib::timeout_add_local_once(
            ADJUSTMENT_INPUT_DEBOUNCE + Duration::from_millis(20),
            move || main_loop_clone.quit(),
        );
        main_loop.run();

        assert_eq!(&*values.borrow(), &[999]);
    }

    fn test_contract() -> NvidiaPrivateApiContract {
        NvidiaPrivateApiContract {
            state: NvidiaPrivateApiState::Verified,
            driver_version: Some("610.57.04".to_owned()),
            vbios_version: Some("98.02.2E.80.50".to_owned()),
            vbios_rom_sha256: Some("rom".to_owned()),
            nvidia_api_sha256: Some("api".to_owned()),
            gsp_firmware_sha256: Some("gsp".to_owned()),
            propagation_topology_fingerprint: Some("topology".to_owned()),
            ..Default::default()
        }
    }

    fn domain(domain: NvidiaClockDomain, voltages: &[u32], base_freq: u32) -> NvidiaVfDomain {
        NvidiaVfDomain {
            domain,
            clock_offset_min_khz: Some(-1_000_000),
            clock_offset_max_khz: Some(1_000_000),
            clock_offset_validated_min_khz: (domain == NvidiaClockDomain::Nvd).then_some(-15_000),
            clock_offset_validated_max_khz: (domain == NvidiaClockDomain::Nvd).then_some(15_000),
            factory_clock_offset_khz: Some(45_000),
            clock_offset_khz: Some(0),
            measured_clock_khz: Some(base_freq),
            frequency_status: Some(lact_schema::NvidiaFrequencyDomainStatus {
                api_domain: match domain {
                    NvidiaClockDomain::Gpc => 0x0000_0001,
                    NvidiaClockDomain::Xbar => 0x0000_0002,
                    NvidiaClockDomain::Sys => 0x0000_0004,
                    NvidiaClockDomain::Nvd => 0x0010_0000,
                },
                flags: 0,
                actual_khz: base_freq,
                target_khz: base_freq + 15_000,
                clock_source: 0,
            }),
            voltage_rail: Some(1),
            voltage_offset_uv: Some(0),
            voltage_offset_min_uv: None,
            voltage_offset_max_uv: None,
            voltage_offset_validated_min_uv: None,
            voltage_offset_validated_max_uv: None,
            point_offset_validated_min_khz: None,
            point_offset_validated_max_khz: None,
            points: voltages
                .iter()
                .enumerate()
                .map(|(index, voltage)| NvidiaDomainVfPoint {
                    index: index as u16,
                    flat_index: index as u16,
                    source_base_freq_khz: base_freq + index as u32 * 100_000,
                    effective_freq_khz: base_freq + 45_000 + index as u32 * 100_000,
                    effective_voltage_uv: *voltage,
                    source_voltage_uv: *voltage,
                    total_freq_offset_khz: 45_000,
                    ..Default::default()
                })
                .collect(),
        }
    }

    fn test_info() -> NvidiaMultiDomainVfInfo {
        NvidiaMultiDomainVfInfo {
            contract: test_contract(),
            domains: vec![
                domain(NvidiaClockDomain::Xbar, &[450_000, 500_000], 200_000),
                domain(
                    NvidiaClockDomain::Sys,
                    &[460_000, 525_000, 600_000],
                    180_000,
                ),
                domain(NvidiaClockDomain::Nvd, &[475_000, 550_000], 160_000),
                domain(
                    NvidiaClockDomain::Gpc,
                    &[450_000, 500_000, 550_000, 600_000],
                    3_000_000,
                ),
            ],
            voltage_rails: vec![NvidiaVoltageRailStatus {
                rail: 1,
                rail_type: 3,
                current_default_uv: 880_000,
                current_target_uv: 880_000,
                sensed_uv: None,
                reliability_limit_uv: 1_000_000,
                maximum_limit_uv: 1_000_000,
                vmin_limit_uv: 870_000,
                ..Default::default()
            }],
            gpc_to_xbar_propagation: Some(NvidiaGpcXbarPropagation {
                topology_index: 5,
                topology_id: 7,
                topology_relation_mask: 0x3ff,
                relation_index: 0,
                relation_type: 3,
                bidirectional: true,
                ratio_u16_16: 0x0000_e660,
                validated_min_ratio_u16_16: Some(0x0000_e560),
                validated_max_ratio_u16_16: Some(0x0000_f333),
                physical_adoption_validated: false,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn offset_range_does_not_hide_mixed_values() {
        assert_eq!(
            value_range([0, 15_000, -1_000].into_iter()),
            "-1000..+15000"
        );
        assert_eq!(value_range([1_000, 1_000].into_iter()), "+1000");
        assert_eq!(optional_signed(None), "Unavailable");
        assert_eq!(ratio_to_u16_16(u16_16_to_ratio(0x0000_e660)), 0x0000_e660);
        assert_eq!(propagation_candidate_khz(3_000_000, 0x0001_0000), 3_000_000);
        assert_eq!(propagation_candidate_khz(3_000_000, 0x0000_e660), 2_699_707);
    }

    #[test]
    fn aggregate_msvdd_target_is_not_presented_as_an_offset_range() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        let text = viewer.msvdd_status_text();
        assert!(text.contains("880.000"));
        assert!(text.contains("870.000"));
        assert!(text.contains("1000.000"));
        assert!(viewer.msvdd_range().is_none());
        assert!(!viewer.msvdd_editable());
    }

    #[test]
    fn selected_domain_exposes_literal_rm_target_and_actual_fields() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        let text = viewer.selected_domain_text();
        assert!(text.contains("215.000"));
        assert!(text.contains("200.000"));
        assert!(text.contains("0x00000000"));
    }

    #[test]
    fn only_the_exact_contract_tested_envelope_authorizes_msvdd_editing() {
        let mut info = test_info();
        for domain in info.domains.iter_mut().filter(|domain| {
            matches!(
                domain.domain,
                NvidiaClockDomain::Xbar | NvidiaClockDomain::Sys | NvidiaClockDomain::Nvd
            )
        }) {
            domain.voltage_offset_min_uv = Some(-50_000);
            domain.voltage_offset_max_uv = Some(50_000);
        }
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info.clone()), None);
        assert!(viewer.msvdd_range().is_none());
        assert!(!viewer.msvdd_editable());

        for domain in info.domains.iter_mut().filter(|domain| {
            matches!(
                domain.domain,
                NvidiaClockDomain::Xbar | NvidiaClockDomain::Sys | NvidiaClockDomain::Nvd
            )
        }) {
            domain.voltage_offset_validated_min_uv = Some(-50_000);
            domain.voltage_offset_validated_max_uv = Some(50_000);
        }
        viewer.load_snapshot(Some(info), None);
        assert_eq!(viewer.msvdd_range(), Some((-50_000, 50_000)));
        assert!(viewer.msvdd_editable());
    }

    #[test]
    fn point_editor_clamps_requests_to_the_measured_domain_envelope() {
        let mut info = test_info();
        let xbar = &mut info.domains[0];
        xbar.point_offset_validated_min_khz = Some(-1_000_000);
        xbar.point_offset_validated_max_khz = Some(1_000_000);
        let xbar = xbar.clone();

        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        assert_eq!(
            viewer.point_offset_range(&xbar, 0),
            Some((-245_000, 1_000_000))
        );
        assert!(viewer.set_draft_point_offset_clamped(&xbar, 0, 2_000_000));
        assert_eq!(
            viewer.draft_point_offset(NvidiaClockDomain::Xbar, 0),
            Some(1_000_000)
        );
        assert!(viewer.set_draft_point_offset_clamped(&xbar, 0, -2_000_000));
        assert_eq!(
            viewer.draft_point_offset(NvidiaClockDomain::Xbar, 0),
            Some(-245_000)
        );
    }

    #[test]
    fn constraint_preview_propagates_a_raw_spike_both_directions() {
        let mut info = test_info();
        info.domains[0] = domain(
            NvidiaClockDomain::Xbar,
            &[450_000, 500_000, 550_000, 600_000],
            200_000,
        );
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .domains
            .get_mut(&NvidiaClockDomain::Xbar)
            .unwrap()
            .point_offsets_khz
            .insert(1, 1_000_000);

        let xbar = viewer.snapshot_domain(NvidiaClockDomain::Xbar).unwrap();
        let raw: Vec<_> = viewer
            .raw_request(&xbar)
            .unwrap()
            .into_iter()
            .map(|point| point.1)
            .collect();
        let resolved: Vec<_> = viewer
            .composed_request(&xbar)
            .unwrap()
            .into_iter()
            .map(|point| point.1)
            .collect();
        assert_eq!(raw, vec![245_000, 1_345_000, 445_000, 545_000]);
        assert_eq!(resolved, vec![955_000, 1_345_000, 1_345_000, 1_345_000]);
    }

    #[test]
    fn flatten_right_uses_point_offsets_instead_of_replacing_absolute_curve_data() {
        let mut info = test_info();
        info.domains[0].point_offset_validated_min_khz = Some(-200_000);
        info.domains[0].point_offset_validated_max_khz = Some(200_000);
        let original = info.domains[0].points.clone();

        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        viewer.allow_point_editing.set_value(true);
        viewer.flatten_from(0, false);

        assert_eq!(
            viewer.draft_point_offset(NvidiaClockDomain::Xbar, 1),
            Some(-100_000)
        );
        assert_eq!(
            viewer.info.borrow().as_ref().unwrap().domains[0].points,
            original
        );
        assert!(viewer.draft_dirty.get());
    }

    #[test]
    fn local_visibility_does_not_change_the_request_draft() {
        let info = test_info();
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        let before = viewer.draft.borrow().clone();
        viewer.show_xbar.set(false);
        viewer.show_sys.set(false);
        assert_eq!(*viewer.draft.borrow(), before);
    }

    #[test]
    fn selecting_an_edit_domain_does_not_change_the_request_draft() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        let before = viewer.draft.borrow().clone();

        viewer.select_edit_domain(NvidiaClockDomain::Sys);
        assert_eq!(viewer.edit_domain.get(), NvidiaClockDomain::Sys);
        assert_eq!(*viewer.draft.borrow(), before);
        assert!(!viewer.draft_dirty.get());

        viewer.select_edit_domain(NvidiaClockDomain::Gpc);
        assert_eq!(viewer.edit_domain.get(), NvidiaClockDomain::Sys);
        assert_eq!(*viewer.draft.borrow(), before);
    }

    #[test]
    fn xbar_and_sys_domain_sliders_keep_independent_values() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        {
            let mut draft = viewer.draft.borrow_mut();
            let draft = draft.as_mut().unwrap();
            draft
                .domains
                .get_mut(&NvidiaClockDomain::Xbar)
                .unwrap()
                .frequency_offset_khz = Some(125_000);
            draft
                .domains
                .get_mut(&NvidiaClockDomain::Sys)
                .unwrap()
                .frequency_offset_khz = Some(-75_000);
        }
        assert_eq!(
            viewer.draft_domain_offset(NvidiaClockDomain::Xbar),
            Some(125_000)
        );
        assert_eq!(
            viewer.draft_domain_offset(NvidiaClockDomain::Sys),
            Some(-75_000)
        );
        assert!(viewer.domain_offset_editable(NvidiaClockDomain::Xbar));
        assert!(viewer.domain_offset_editable(NvidiaClockDomain::Sys));
        assert!(!viewer.domain_offset_editable(NvidiaClockDomain::Nvd));
        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .domains
            .get_mut(&NvidiaClockDomain::Nvd)
            .unwrap()
            .experimental = true;
        assert!(viewer.domain_offset_editable(NvidiaClockDomain::Nvd));
    }

    #[test]
    fn propagation_requires_explicit_opt_in_when_physical_adoption_is_unverified() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        assert!(!viewer.propagation_editable());

        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .allow_unverified_propagation_control = true;
        assert!(viewer.propagation_editable());
    }

    #[test]
    fn nvd_point_editor_remains_disabled_without_adopted_control() {
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(test_info()), None);
        viewer.select_edit_domain(NvidiaClockDomain::Nvd);
        assert!(!viewer.point_editable());

        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .domains
            .get_mut(&NvidiaClockDomain::Nvd)
            .unwrap()
            .experimental = true;
        assert!(!viewer.point_editable());
    }

    #[test]
    fn composed_request_adds_only_draft_deltas() {
        let info = test_info();
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        {
            let mut draft = viewer.draft.borrow_mut();
            let xbar = draft
                .as_mut()
                .unwrap()
                .domains
                .get_mut(&NvidiaClockDomain::Xbar)
                .unwrap();
            xbar.frequency_offset_khz = Some(30_000);
            xbar.point_offsets_khz.insert(0, -15_000);
            xbar.msvdd_offset_uv = Some(10_000);
        }
        let xbar = viewer.snapshot_domain(NvidiaClockDomain::Xbar).unwrap();
        let runtime = (
            xbar.points[0].effective_voltage_uv,
            xbar.points[0].effective_freq_khz,
        );
        let request = viewer.composed_request(&xbar).unwrap();
        assert_eq!(request[0].0, i64::from(runtime.0) + 10_000);
        assert_eq!(request[0].1, i64::from(runtime.1) + 15_000);
        assert_eq!(
            (
                xbar.points[0].effective_voltage_uv,
                xbar.points[0].effective_freq_khz
            ),
            runtime
        );
    }

    #[test]
    fn composed_request_subtracts_runtime_controls_before_adding_draft() {
        let mut info = test_info();
        let xbar = &mut info.domains[0];
        xbar.clock_offset_khz = Some(40_000);
        xbar.voltage_offset_uv = Some(15_000);
        xbar.points[0].control_freq_offset_khz = -10_000;

        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        {
            let mut draft = viewer.draft.borrow_mut();
            let xbar = draft
                .as_mut()
                .unwrap()
                .domains
                .get_mut(&NvidiaClockDomain::Xbar)
                .unwrap();
            xbar.frequency_offset_khz = Some(-20_000);
            xbar.point_offsets_khz.insert(0, 25_000);
            xbar.msvdd_offset_uv = Some(-5_000);
        }

        let xbar = viewer.snapshot_domain(NvidiaClockDomain::Xbar).unwrap();
        let request = viewer.composed_request(&xbar).unwrap();
        assert_eq!(
            request[0],
            (
                i64::from(xbar.points[0].effective_voltage_uv) - 20_000,
                i64::from(xbar.points[0].effective_freq_khz) - 25_000,
            )
        );
    }

    #[test]
    fn composite_msvdd_summary_exposes_mixed_native_values() {
        let mut info = test_info();
        for domain in &mut info.domains {
            domain.voltage_offset_validated_min_uv = Some(-1_000);
            domain.voltage_offset_validated_max_uv = Some(1_000);
        }
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .domains
            .get_mut(&NvidiaClockDomain::Sys)
            .unwrap()
            .msvdd_offset_uv = Some(10_000);

        assert!(viewer.msvdd_range_text().contains("Mixed"));
        assert_eq!(viewer.composite_msvdd_value(), None);
        assert_eq!(
            viewer.draft_voltage_offset(NvidiaClockDomain::Xbar),
            Some(0)
        );
        assert_eq!(
            viewer.draft_voltage_offset(NvidiaClockDomain::Sys),
            Some(10_000)
        );
        assert_eq!(viewer.draft_voltage_offset(NvidiaClockDomain::Nvd), Some(0));
        assert!(viewer.msvdd_domain_editable(NvidiaClockDomain::Xbar));
        assert!(viewer.msvdd_domain_editable(NvidiaClockDomain::Sys));
        assert!(viewer.msvdd_domain_editable(NvidiaClockDomain::Nvd));
        assert!(!viewer.msvdd_domain_editable(NvidiaClockDomain::Gpc));
    }

    #[test]
    fn propagation_ratio_draft_does_not_rewrite_the_xbar_curve() {
        let info = test_info();
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        let xbar = viewer.snapshot_domain(NvidiaClockDomain::Xbar).unwrap();
        let before = viewer.composed_request(&xbar).unwrap();

        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .gpc_to_xbar_ratio_u16_16 = Some(0x0001_0000);

        assert_eq!(viewer.composed_request(&xbar).unwrap(), before);
        assert_eq!(viewer.draft_propagation_ratio(), Some(0x0001_0000));
    }

    #[test]
    fn quarantined_runtime_cannot_create_a_draft() {
        let mut info = test_info();
        info.contract.state = NvidiaPrivateApiState::ReadOnlyQuarantined;
        assert!(draft_from_runtime(&info).is_none());
    }

    #[test]
    fn persisted_draft_is_loaded_only_for_the_exact_runtime_contract() {
        let info = test_info();
        let mut configured = draft_from_runtime(&info).unwrap();
        configured
            .domains
            .get_mut(&NvidiaClockDomain::Xbar)
            .unwrap()
            .frequency_offset_khz = Some(75_000);

        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info.clone()), Some(configured.clone()));
        assert_eq!(
            viewer.draft_domain_offset(NvidiaClockDomain::Xbar),
            Some(75_000)
        );
        assert!(!viewer.draft_dirty.get());

        let mut changed_runtime = info;
        changed_runtime.contract.vbios_rom_sha256 = Some("new-rom".to_owned());
        viewer.load_snapshot(Some(changed_runtime), Some(configured));

        // The old profile remains outside this viewer, but is not adopted as
        // the active draft after a driver/VBIOS contract change.
        assert_eq!(viewer.draft_domain_offset(NvidiaClockDomain::Xbar), Some(0));
        assert!(!viewer.draft_dirty.get());
        assert_eq!(viewer.get_draft_config(), None);
    }

    #[test]
    fn topology_fingerprint_change_quarantines_a_persisted_draft() {
        let info = test_info();
        let mut configured = draft_from_runtime(&info).unwrap();
        configured
            .domains
            .get_mut(&NvidiaClockDomain::Xbar)
            .unwrap()
            .frequency_offset_khz = Some(75_000);
        let mut changed_runtime = info;
        changed_runtime.contract.propagation_topology_fingerprint = Some("new-topology".to_owned());

        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(changed_runtime), Some(configured));

        assert_eq!(viewer.draft_domain_offset(NvidiaClockDomain::Xbar), Some(0));
        assert_eq!(viewer.get_draft_config(), None);
    }

    #[test]
    fn fresh_effective_readback_does_not_overwrite_an_unsubmitted_draft() {
        let info = test_info();
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info.clone()), None);
        viewer
            .draft
            .borrow_mut()
            .as_mut()
            .unwrap()
            .domains
            .get_mut(&NvidiaClockDomain::Xbar)
            .unwrap()
            .frequency_offset_khz = Some(75_000);
        viewer.draft_dirty.set(true);

        let mut fresh = info;
        fresh.domains[0].points[0].effective_freq_khz += 15_000;
        viewer.load_snapshot(Some(fresh), None);

        assert_eq!(
            viewer.draft_domain_offset(NvidiaClockDomain::Xbar),
            Some(75_000)
        );
        assert!(viewer.draft_dirty.get());
        assert_eq!(
            viewer
                .snapshot_domain(NvidiaClockDomain::Xbar)
                .unwrap()
                .points[0]
                .effective_freq_khz,
            260_000
        );
    }

    #[test]
    fn chart_accepts_domains_with_different_voltage_grids() {
        let info = test_info();
        let viewer = MsvddCurveViewer::default();
        viewer.load_snapshot(Some(info), None);
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 900, 600).unwrap();
        let context = cairo::Context::new(&surface).unwrap();
        viewer.draw_chart(&context, 900, 600, PlotColorScheme::default());
        viewer.draw_propagation_chart(&context, 900, 300, PlotColorScheme::default());
    }
}
