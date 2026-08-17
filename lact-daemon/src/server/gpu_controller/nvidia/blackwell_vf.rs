//! Contract-bound support for the private R610.57.04 global clock V/F objects.
//!
//! These layouts are not a stable Nvidia API. Read paths discover point banks
//! and bounds from fresh INFO responses. The write path is a full-preimage
//! transaction for XBAR/SYS domain and point frequency offsets plus the
//! composite XBAR/SYS/NVD MSVDD rail offset. NVD point/frequency and propagation
//! drafts remain read-only until their own adoption gates pass.

use super::driver::DriverHandle;
use anyhow::{Context, anyhow, ensure};
use lact_schema::{
    NvidiaClockDomain, NvidiaDomainVfPoint, NvidiaGpcXbarPropagation, NvidiaMultiDomainVfInfo,
    NvidiaPrivateApiContract, NvidiaPrivateApiState, NvidiaVfDomain,
    config::{BlackwellContractBinding, BlackwellControlConfiguration},
};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{Read as _, Write as _},
    mem::size_of,
    os::unix::fs::FileExt as _,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const VALIDATED_DRIVER_VERSION: &str = "610.57.04";
const VALIDATED_VBIOS_VERSION: &str = "98.02.2E.80.50";
const VALIDATED_NVIDIA_API_SHA256: &str =
    "fea6a0090bbdca9b294682b34a8808e1a4e3f6613f9b6684b412893d5047cef8";
const VALIDATED_GSP_SHA256: &str =
    "c0156954f3e048d56011524e0c2ae2881bb6db8173b53f9b2f4eb94197f02999";
const VALIDATED_VBIOS_ROM_SHA256: &str =
    "f9a4bcf866c216f633ca322d14ff9de02e8238aeee93ebe7de0a20ab9c5f77cf";

const CLK_MEASURE_FREQ: u32 = 0x2080_9006;
const CLK_DOMAINS_GET_INFO: u32 = 0x2080_9019;
const CLK_DOMAINS_INFO_SIZE: usize = 0x3030;
const CLK_DOMAINS_GET_CONTROL: u32 = 0x2080_901b;
const CLK_DOMAINS_SET_CONTROL: u32 = 0x2080_d01c;
const CLK_DOMAINS_CONTROL_SIZE: usize = 0x083c;
const CLK_VF_POINTS_GET_INFO: u32 = 0x2080_9021;
const CLK_VF_POINTS_GET_STATUS: u32 = 0x2080_9022;
const CLK_VF_POINTS_GET_CONTROL: u32 = 0x2080_9023;
const CLK_VF_POINTS_SET_CONTROL: u32 = 0x2080_d024;
const CLK_VF_POINTS_INFO_SIZE: usize = 0x8208;
const CLK_VF_POINTS_STATUS_SIZE: usize = 0x98208;
const CLK_VF_POINTS_CONTROL_SIZE: usize = 0x1020c;
const CLK_PROP_TOPS_GET_INFO: u32 = 0x2080_907d;
const CLK_PROP_TOPS_GET_STATUS: u32 = 0x2080_907e;
const CLK_PROP_TOPS_GET_CONTROL: u32 = 0x2080_907f;
const CLK_PROP_TOPS_INFO_SIZE: usize = 0x5f14;
const CLK_PROP_TOPS_STATUS_SIZE: usize = 0x002c;
const CLK_PROP_TOPS_CONTROL_SIZE: usize = 0x002c;
const CLK_TOP_PROP_RELS_GET_INFO: u32 = 0x2080_9081;
const CLK_TOP_PROP_RELS_GET_CONTROL: u32 = 0x2080_9083;
const CLK_TOP_PROP_RELS_SET_CONTROL: u32 = 0x2080_d084;
const CLK_TOP_PROP_RELS_INFO_SIZE: usize = 0x1518;
const CLK_TOP_PROP_RELS_CONTROL_SIZE: usize = 0x0c18;

const PRIMARY_MASK_OFFSET: usize = 0x004;
const PRIMARY_MASK_WORDS: usize = 64;
const INFO_RECORD_BASE: usize = 0x104;
const INFO_RECORD_STRIDE: usize = 0x008;
const INFO_SOURCE_VOLTAGE_OFFSET: usize = 0x004;
const CONTROL_RECORD_BASE: usize = 0x108;
const CONTROL_RECORD_STRIDE: usize = 0x010;
const CONTROL_TYPE_OFFSET: usize = 0x001;
const CONTROL_GUARD_OFFSET: usize = 0x004;
const CONTROL_FREQ_OFFSET: usize = 0x008;
const STATUS_RECORD_BASE: usize = 0x0d8;
const STATUS_RECORD_STRIDE: usize = 0x098;
const STATUS_TYPE_OFFSET: usize = 0x02c;
const STATUS_EFFECTIVE_VOLTAGE_OFFSET: usize = 0x030;
const STATUS_EFFECTIVE_FREQ_OFFSET: usize = 0x034;
const STATUS_SOURCE_BASE_FREQ_OFFSET: usize = 0x038;
const STATUS_SOURCE_VOLTAGE_OFFSET: usize = 0x044;
const STATUS_TOTAL_FREQ_OFFSET: usize = 0x080;
const STATUS_TOTAL_VOLTAGE_OFFSET: usize = 0x088;
const DOMAIN_INFO_HEADER_SIZE: usize = 0x030;
const DOMAIN_INFO_STRIDE: usize = 0x180;
const DOMAIN_INFO_MIN_OFFSET_MHZ: usize = 0x026;
const DOMAIN_INFO_MAX_OFFSET_MHZ: usize = 0x028;
const DOMAIN_INFO_FACTORY_OFFSET_KHZ: usize = 0x030;
const DOMAIN_HEADER_SIZE: usize = 0x03c;
const DOMAIN_STRIDE: usize = 0x040;
const DOMAIN_FREQ_MODE: usize = 0x008;
const DOMAIN_FREQ_OFFSET: usize = 0x00c;
const DOMAIN_RAIL_OFFSET_BASE: usize = 0x010;
const CONTROLLABLE_DOMAIN_MASK: u32 = 0xff;
const VOLTAGE_POINT_MARKER: u16 = 0x1111;
const VOLTAGE_POINT_CONTROL_TYPE: u8 = 0x11;
const PROP_TOP_VALID_MASK_OFFSET: usize = 0x004;
const PROP_TOP_ENTRY_BASE: usize = 0x00c;
const PROP_TOP_ENTRY_STRIDE: usize = 0x2f8;
const PROP_TOP_ID_OFFSET: usize = 0x005;
const PROP_TOP_REL_MASK_OFFSET: usize = 0x008;
const PROP_TOP_PATH_BASE: usize = 0x028;
const PROP_TOP_PATH_COLUMNS: usize = 19;
const PROP_TOP_KNOWN_DOMAINS: usize = 9;
const PROP_TOP_ACTIVE_ID_OFFSET: usize = 0x009;
const PROP_TOP_AUTO_ID: u8 = 0xff;
const PROP_REL_VALID_MASK_OFFSET: usize = 0x004;
const PROP_REL_INFO_ENTRY_BASE: usize = 0x128;
const PROP_REL_INFO_ENTRY_STRIDE: usize = 0x014;
const PROP_REL_CONTROL_HEADER_SIZE: usize = 0x024;
const PROP_REL_CONTROL_ENTRY_BASE: usize = 0x024;
const PROP_REL_CONTROL_ENTRY_STRIDE: usize = 0x00c;
const PROP_REL_RATIO_OFFSET: usize = 0x008;
const PROP_REL_RATIO_TYPE: u8 = 3;
const PROP_DOMAIN_GPC: u8 = 0;
const PROP_DOMAIN_XBAR: u8 = 1;

// This is not a vendor-published safe range. Both endpoints must pass the
// ignored live adoption/restore test on the complete contract pinned above.
const VALIDATED_MSVDD_OFFSET_MIN_UV: i32 = -50_000;
const VALIDATED_MSVDD_OFFSET_MAX_UV: i32 = 50_000;
const VALIDATED_POINT_OFFSET_MIN_KHZ: i32 = -1_000_000;
const VALIDATED_POINT_OFFSET_MAX_KHZ: i32 = 1_000_000;
const VALIDATED_PROP_RATIO_MIN_U16_16: u32 = 0x0000_e560;
const VALIDATED_PROP_RATIO_MAX_U16_16: u32 = 0x0000_f333;

const DOMAIN_LAYOUT: [(NvidiaClockDomain, usize, u8); 4] = [
    (NvidiaClockDomain::Gpc, 0, 0),
    (NvidiaClockDomain::Xbar, 1, 1),
    (NvidiaClockDomain::Sys, 3, 1),
    (NvidiaClockDomain::Nvd, 4, 1),
];

struct DisableRom<'a>(&'a Path);

pub(super) enum DomainControlApply {
    Skipped(String),
    Unchanged,
    Applied(BlackwellControlRestorePoint),
}

pub(super) struct BlackwellControlRestorePoint {
    contract_binding: BlackwellContractBinding,
    domain_control: Option<Vec<u8>>,
    vf_control: Option<Vec<u8>>,
    propagation_control: Option<Vec<u8>>,
}

impl Drop for DisableRom<'_> {
    fn drop(&mut self) {
        let _ = set_pci_rom_enabled(self.0, false);
    }
}

pub(super) fn read(
    driver: &DriverHandle,
    mut contract: NvidiaPrivateApiContract,
) -> anyhow::Result<NvidiaMultiDomainVfInfo> {
    if contract.state == NvidiaPrivateApiState::Unsupported {
        return Ok(NvidiaMultiDomainVfInfo {
            contract,
            read_timestamp_ms: now_ms(),
            domains: Vec::new(),
            gpc_to_xbar_propagation: None,
            ..Default::default()
        });
    }

    let mut info = vec![0; CLK_VF_POINTS_INFO_SIZE];
    driver
        .query_private_control(CLK_VF_POINTS_GET_INFO, &mut info)
        .context("Could not read global V/F point INFO")?;

    let runs = discover_voltage_runs(&info)?;
    ensure!(
        runs.len() == 5,
        "Unexpected global V/F topology: expected five voltage-point banks, got {}",
        runs.len()
    );
    ensure!(
        runs[..4].iter().all(|run| run.len() == runs[0].len()),
        "Unexpected global V/F topology: GPC/XBAR/SYS/NVD point counts differ"
    );

    let selected_runs = [&runs[0], &runs[1], &runs[2], &runs[3]];
    let mut status = vec![0; CLK_VF_POINTS_STATUS_SIZE];
    let mut control = vec![0; CLK_VF_POINTS_CONTROL_SIZE];
    for run in selected_runs {
        for &flat_index in run {
            set_mask_bit(&mut status, flat_index)?;
            set_mask_bit(&mut control, flat_index)?;
        }
    }
    driver
        .query_private_control(CLK_VF_POINTS_GET_STATUS, &mut status)
        .context("Could not read global V/F point STATUS")?;
    driver
        .query_private_control(CLK_VF_POINTS_GET_CONTROL, &mut control)
        .context("Could not read global V/F point CONTROL")?;

    let mut domain_info = vec![0; CLK_DOMAINS_INFO_SIZE];
    driver
        .query_private_control(CLK_DOMAINS_GET_INFO, &mut domain_info)
        .context("Could not read global clock-domain INFO")?;

    let domain_control = get_domain_control(driver)?;

    let mut domains = parse_domains(&status, &control, &domain_info, &domain_control, &runs)?;
    for domain in &mut domains {
        domain.measured_clock_khz = measure_clock(driver, domain.domain).ok();
    }
    let gpc_to_xbar_propagation = match read_gpc_to_xbar_propagation(driver) {
        Ok((propagation, fingerprint)) => {
            contract.propagation_topology_fingerprint = Some(fingerprint);
            Some(propagation)
        }
        Err(err) => {
            contract.state = NvidiaPrivateApiState::ReadOnlyQuarantined;
            contract.reason = Some(format!(
                "multi-domain V/F is readable, but propagation topology validation failed: {err:#}"
            ));
            None
        }
    };
    Ok(NvidiaMultiDomainVfInfo {
        contract,
        read_timestamp_ms: now_ms(),
        domains,
        gpc_to_xbar_propagation,
        ..Default::default()
    })
}

pub(super) fn apply_domain_control(
    driver: &DriverHandle,
    contract: NvidiaPrivateApiContract,
    config: &BlackwellControlConfiguration,
) -> anyhow::Result<DomainControlApply> {
    let runtime = match read(driver, contract) {
        Ok(runtime) => runtime,
        Err(err) => {
            return Ok(DomainControlApply::Skipped(format!(
                "fresh private read failed before write: {err:#}"
            )));
        }
    };
    if runtime.contract.state != NvidiaPrivateApiState::Verified {
        return Ok(DomainControlApply::Skipped(
            runtime
                .contract
                .reason
                .clone()
                .unwrap_or_else(|| "private control contract is not verified".to_owned()),
        ));
    }
    if !config.contract_binding.matches_runtime(&runtime.contract) {
        return Ok(DomainControlApply::Skipped(
            "saved Blackwell control binding does not match the fresh runtime contract".to_owned(),
        ));
    }

    let domain_before = match get_domain_control(driver) {
        Ok(control) => control,
        Err(err) => {
            return Ok(DomainControlApply::Skipped(format!(
                "could not capture a complete clock-domain preimage: {err:#}"
            )));
        }
    };
    let domain_desired = compile_domain_control(&domain_before, &runtime, config)?;
    let domain_changed = domain_desired != domain_before;

    let vf_plan = if has_point_control_request(config) {
        let before = match get_vf_control(driver, &runtime) {
            Ok(control) => control,
            Err(err) => {
                return Ok(DomainControlApply::Skipped(format!(
                    "could not capture complete XBAR/SYS V/F preimages: {err:#}"
                )));
            }
        };
        let desired = compile_vf_control(&before, &runtime, config)?;
        (desired != before).then_some((before, desired))
    } else {
        None
    };
    let propagation_plan = if config.gpc_to_xbar_ratio_u16_16.is_some() {
        let before = get_propagation_control(driver)?;
        let desired = compile_propagation_control(&before, &runtime, config)?;
        (desired != before).then_some((before, desired))
    } else {
        None
    };
    if !domain_changed && vf_plan.is_none() && propagation_plan.is_none() {
        return Ok(DomainControlApply::Unchanged);
    }

    let apply_result = (|| -> anyhow::Result<()> {
        if domain_changed {
            set_and_verify_domain_control(driver, &domain_desired)?;
        }
        if let Some((_, desired)) = &vf_plan {
            set_and_verify_vf_control(driver, desired)?;
        }
        if let Some((_, desired)) = &propagation_plan {
            set_and_verify_propagation_control(driver, desired)?;
        }
        Ok(())
    })();
    if let Err(err) = apply_result {
        let restore_result = restore_control_preimages(
            driver,
            propagation_plan
                .as_ref()
                .map(|(before, _)| before.as_slice()),
            vf_plan.as_ref().map(|(before, _)| before.as_slice()),
            domain_changed.then_some(domain_before.as_slice()),
        );
        return Err(with_restore_result(&err, restore_result));
    }

    Ok(DomainControlApply::Applied(BlackwellControlRestorePoint {
        contract_binding: config.contract_binding.clone(),
        domain_control: domain_changed.then_some(domain_before),
        vf_control: vf_plan.map(|(before, _)| before),
        propagation_control: propagation_plan.map(|(before, _)| before),
    }))
}

pub(super) fn restore_domain_control(
    driver: &DriverHandle,
    contract: NvidiaPrivateApiContract,
    restore_point: &BlackwellControlRestorePoint,
) -> anyhow::Result<()> {
    let runtime = read(driver, contract).context("Could not validate contract before restore")?;
    ensure!(
        restore_point
            .contract_binding
            .matches_runtime(&runtime.contract),
        "refusing Blackwell clock-domain restore after the private control contract changed"
    );
    restore_control_preimages(
        driver,
        restore_point.propagation_control.as_deref(),
        restore_point.vf_control.as_deref(),
        restore_point.domain_control.as_deref(),
    )
    .context("Could not restore complete Blackwell control preimages")
}

fn compile_domain_control(
    before: &[u8],
    runtime: &NvidiaMultiDomainVfInfo,
    config: &BlackwellControlConfiguration,
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        before.len() == CLK_DOMAINS_CONTROL_SIZE,
        "Unexpected clock-domain control size: {:#x}",
        before.len()
    );
    ensure!(
        load_u32(before, PRIMARY_MASK_OFFSET)? == CONTROLLABLE_DOMAIN_MASK,
        "Unexpected controllable clock-domain mask in preimage"
    );

    let mut desired = before.to_vec();
    for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
        let Some(requested) = config
            .domains
            .get(&domain)
            .and_then(|domain| domain.frequency_offset_khz)
        else {
            continue;
        };
        let live = runtime
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("fresh runtime has no {domain:?} domain"))?;
        let min = live
            .clock_offset_min_khz
            .with_context(|| format!("fresh {domain:?} minimum offset is unavailable"))?;
        let max = live
            .clock_offset_max_khz
            .with_context(|| format!("fresh {domain:?} maximum offset is unavailable"))?;
        ensure!(
            (min..=max).contains(&requested),
            "requested {domain:?} offset {requested} kHz is outside fresh range {min}..{max} kHz"
        );

        let domain_index = domain_layout(domain)
            .map(|(_, index, _)| index)
            .with_context(|| format!("no private layout for {domain:?}"))?;
        let base = DOMAIN_HEADER_SIZE + domain_index * DOMAIN_STRIDE;
        *desired
            .get_mut(base + DOMAIN_FREQ_MODE)
            .context("clock-domain frequency mode exceeds control payload")? = 0;
        store_i32(&mut desired, base + DOMAIN_FREQ_OFFSET, requested)?;
    }

    compile_composite_msvdd_control(&mut desired, runtime, config)?;
    Ok(desired)
}

fn compile_composite_msvdd_control(
    desired: &mut [u8],
    runtime: &NvidiaMultiDomainVfInfo,
    config: &BlackwellControlConfiguration,
) -> anyhow::Result<()> {
    let domains = [
        NvidiaClockDomain::Xbar,
        NvidiaClockDomain::Sys,
        NvidiaClockDomain::Nvd,
    ];
    let requested = domains.map(|domain| {
        config
            .domains
            .get(&domain)
            .and_then(|config| config.msvdd_offset_uv)
    });
    if requested.iter().all(Option::is_none) {
        return Ok(());
    }
    ensure!(
        requested.iter().all(Option::is_some),
        "composite MSVDD control requires XBAR, SYS and NVD offsets together"
    );
    let requested = requested.map(Option::unwrap);

    let mut live = [0; 3];
    for (index, domain) in domains.into_iter().enumerate() {
        let snapshot = runtime
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("fresh runtime has no {domain:?} domain"))?;
        ensure!(
            snapshot.voltage_rail == Some(1),
            "fresh {domain:?} domain is not mapped to MSVDD rail 1"
        );
        ensure!(
            snapshot.voltage_offset_validated_min_uv == Some(VALIDATED_MSVDD_OFFSET_MIN_UV)
                && snapshot.voltage_offset_validated_max_uv == Some(VALIDATED_MSVDD_OFFSET_MAX_UV),
            "fresh {domain:?} exact-contract MSVDD envelope is unavailable or changed"
        );
        live[index] = snapshot
            .voltage_offset_uv
            .with_context(|| format!("fresh {domain:?} MSVDD offset is unavailable"))?;
    }
    let changes_voltage = requested != live;
    if changes_voltage {
        ensure!(
            requested[0] == requested[1] && requested[1] == requested[2],
            "changed composite MSVDD request must use one common XBAR/SYS/NVD offset"
        );
        ensure!(
            (VALIDATED_MSVDD_OFFSET_MIN_UV..=VALIDATED_MSVDD_OFFSET_MAX_UV).contains(&requested[0]),
            "requested composite MSVDD offset {} uV is outside the exact-contract experimental envelope {}..{} uV",
            requested[0],
            VALIDATED_MSVDD_OFFSET_MIN_UV,
            VALIDATED_MSVDD_OFFSET_MAX_UV,
        );
    }

    for (domain, requested) in domains.into_iter().zip(requested) {
        let (_, domain_index, rail) =
            domain_layout(domain).with_context(|| format!("no private layout for {domain:?}"))?;
        ensure!(rail == 1, "{domain:?} private layout is not on rail 1");
        let base = DOMAIN_HEADER_SIZE + domain_index * DOMAIN_STRIDE;
        store_i32(
            desired,
            base + DOMAIN_RAIL_OFFSET_BASE + usize::from(rail) * 4,
            requested,
        )?;
    }
    Ok(())
}

fn has_point_control_request(config: &BlackwellControlConfiguration) -> bool {
    [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys]
        .into_iter()
        .any(|domain| {
            config
                .domains
                .get(&domain)
                .is_some_and(|config| !config.point_offsets_khz.is_empty())
        })
}

fn get_vf_control(
    driver: &DriverHandle,
    runtime: &NvidiaMultiDomainVfInfo,
) -> anyhow::Result<Vec<u8>> {
    let mut requested = vec![0; CLK_VF_POINTS_CONTROL_SIZE];
    for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
        let snapshot = runtime
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("fresh runtime has no {domain:?} V/F bank"))?;
        ensure!(
            snapshot.points.len() == 127,
            "fresh {domain:?} V/F bank has {} points instead of 127",
            snapshot.points.len()
        );
        for point in &snapshot.points {
            set_mask_bit(&mut requested, usize::from(point.flat_index))?;
        }
    }
    get_vf_control_with_mask(driver, &requested)
}

fn get_vf_control_with_mask(
    driver: &DriverHandle,
    mask_template: &[u8],
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        mask_template.len() == CLK_VF_POINTS_CONTROL_SIZE,
        "Unexpected V/F control mask template size: {:#x}",
        mask_template.len()
    );
    let mask_end = PRIMARY_MASK_OFFSET + PRIMARY_MASK_WORDS * 4;
    let mut control = vec![0; CLK_VF_POINTS_CONTROL_SIZE];
    control[PRIMARY_MASK_OFFSET..mask_end]
        .copy_from_slice(&mask_template[PRIMARY_MASK_OFFSET..mask_end]);
    driver
        .query_private_control(CLK_VF_POINTS_GET_CONTROL, &mut control)
        .context("Could not read XBAR/SYS V/F point CONTROL")?;
    ensure!(
        control[PRIMARY_MASK_OFFSET..mask_end] == mask_template[PRIMARY_MASK_OFFSET..mask_end],
        "Driver returned a different XBAR/SYS V/F point mask"
    );
    validate_vf_control_records(&control)?;
    Ok(control)
}

fn validate_vf_control_records(control: &[u8]) -> anyhow::Result<()> {
    for flat_index in active_primary_indices(control)? {
        let record = CONTROL_RECORD_BASE + flat_index * CONTROL_RECORD_STRIDE;
        ensure!(
            load_u8(control, record + CONTROL_TYPE_OFFSET)? == VOLTAGE_POINT_CONTROL_TYPE,
            "V/F control flat point {flat_index} is not a voltage point"
        );
        ensure!(
            load_u8(control, record + CONTROL_GUARD_OFFSET)? == 0,
            "V/F control flat point {flat_index} has a nonzero guard byte"
        );
    }
    Ok(())
}

fn compile_vf_control(
    before: &[u8],
    runtime: &NvidiaMultiDomainVfInfo,
    config: &BlackwellControlConfiguration,
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        before.len() == CLK_VF_POINTS_CONTROL_SIZE,
        "Unexpected V/F control preimage size: {:#x}",
        before.len()
    );
    validate_vf_control_records(before)?;
    let point_offset_min_khz = VALIDATED_POINT_OFFSET_MIN_KHZ;
    let point_offset_max_khz = VALIDATED_POINT_OFFSET_MAX_KHZ;
    let mut desired = before.to_vec();
    for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
        let Some(domain_config) = config
            .domains
            .get(&domain)
            .filter(|config| !config.point_offsets_khz.is_empty())
        else {
            continue;
        };
        let requests = &domain_config.point_offsets_khz;
        let snapshot = runtime
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("fresh runtime has no {domain:?} V/F bank"))?;
        ensure!(
            snapshot.point_offset_validated_min_khz == Some(VALIDATED_POINT_OFFSET_MIN_KHZ)
                && snapshot.point_offset_validated_max_khz == Some(VALIDATED_POINT_OFFSET_MAX_KHZ),
            "fresh {domain:?} exact-contract point envelope is unavailable or changed"
        );
        for (&native_index, &requested) in requests {
            let point = snapshot
                .points
                .get(usize::from(native_index))
                .with_context(|| format!("{domain:?} point {native_index} does not exist"))?;
            ensure!(
                point.index == native_index,
                "fresh {domain:?} native point order changed at {native_index}"
            );
            let flat_index = usize::from(point.flat_index);
            let record = CONTROL_RECORD_BASE + flat_index * CONTROL_RECORD_STRIDE;
            ensure!(
                load_i32(before, record + CONTROL_FREQ_OFFSET)? == point.control_freq_offset_khz,
                "fresh {domain:?} point {native_index} CONTROL disagrees with STATUS snapshot"
            );
            if requested != point.control_freq_offset_khz {
                ensure!(
                    (point_offset_min_khz..=point_offset_max_khz).contains(&requested),
                    "requested {domain:?} point {native_index} offset {requested} kHz is outside the exact-contract experimental envelope {point_offset_min_khz}..{point_offset_max_khz} kHz",
                );
            }
            let runtime_domain_offset = snapshot
                .clock_offset_khz
                .with_context(|| format!("fresh {domain:?} domain offset is unavailable"))?;
            let desired_domain_offset = domain_config
                .frequency_offset_khz
                .unwrap_or(runtime_domain_offset);
            let raw_frequency_khz = i64::from(point.source_base_freq_khz)
                + i64::from(point.total_freq_offset_khz)
                - i64::from(runtime_domain_offset)
                - i64::from(point.control_freq_offset_khz)
                + i64::from(desired_domain_offset)
                + i64::from(requested);
            ensure!(
                (0..=i64::from(u32::MAX)).contains(&raw_frequency_khz),
                "requested {domain:?} point {native_index} offset {requested} kHz produces an invalid raw frequency {raw_frequency_khz} kHz on the fresh curve",
            );
            store_i32(&mut desired, record + CONTROL_FREQ_OFFSET, requested)?;
        }
    }
    Ok(desired)
}

fn get_propagation_control(driver: &DriverHandle) -> anyhow::Result<Vec<u8>> {
    let mut info = vec![0; CLK_TOP_PROP_RELS_INFO_SIZE];
    driver
        .query_private_control(CLK_TOP_PROP_RELS_GET_INFO, &mut info)
        .context("Could not read propagation relation INFO before CONTROL")?;
    let mut control = vec![0; CLK_TOP_PROP_RELS_CONTROL_SIZE];
    control[..PROP_REL_CONTROL_HEADER_SIZE].copy_from_slice(&info[..PROP_REL_CONTROL_HEADER_SIZE]);
    driver
        .query_private_control(CLK_TOP_PROP_RELS_GET_CONTROL, &mut control)
        .context("Could not read propagation relation CONTROL")?;
    Ok(control)
}

fn compile_propagation_control(
    before: &[u8],
    runtime: &NvidiaMultiDomainVfInfo,
    config: &BlackwellControlConfiguration,
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        before.len() == CLK_TOP_PROP_RELS_CONTROL_SIZE,
        "Unexpected propagation control preimage size"
    );
    let requested = config
        .gpc_to_xbar_ratio_u16_16
        .context("propagation compiler called without a ratio request")?;
    let propagation = runtime
        .gpc_to_xbar_propagation
        .as_ref()
        .context("fresh runtime has no GPC-to-XBAR propagation relation")?;
    ensure!(
        propagation.relation_type == PROP_REL_RATIO_TYPE
            && propagation.relation_index < 32
            && propagation.validated_min_ratio_u16_16 == Some(VALIDATED_PROP_RATIO_MIN_U16_16)
            && propagation.validated_max_ratio_u16_16 == Some(VALIDATED_PROP_RATIO_MAX_U16_16),
        "fresh GPC-to-XBAR relation is outside the validated ratio contract"
    );
    let record = PROP_REL_CONTROL_ENTRY_BASE
        + usize::from(propagation.relation_index) * PROP_REL_CONTROL_ENTRY_STRIDE;
    ensure!(
        load_u32(before, record + PROP_REL_RATIO_OFFSET)? == propagation.ratio_u16_16,
        "fresh propagation CONTROL disagrees with runtime snapshot"
    );
    if requested != propagation.ratio_u16_16 {
        ensure!(
            propagation.physical_adoption_validated
                || config.allow_unverified_propagation_control
                || std::env::var("LACT_ALLOW_BLACKWELL_PROP_RATIO_SET_TEST").as_deref() == Ok("1"),
            "GPC-to-XBAR ratio control requires explicit experimental opt-in because it has exact SET/readback evidence but no generally discriminating physical-adoption result"
        );
        ensure!(
            (VALIDATED_PROP_RATIO_MIN_U16_16..=VALIDATED_PROP_RATIO_MAX_U16_16)
                .contains(&requested),
            "requested GPC-to-XBAR ratio 0x{requested:08x} is outside exact-contract experimental envelope 0x{VALIDATED_PROP_RATIO_MIN_U16_16:08x}..0x{VALIDATED_PROP_RATIO_MAX_U16_16:08x}"
        );
    }
    let mut desired = before.to_vec();
    store_u32(&mut desired, record + PROP_REL_RATIO_OFFSET, requested)?;
    Ok(desired)
}

fn get_domain_control(driver: &DriverHandle) -> anyhow::Result<Vec<u8>> {
    let mut control = vec![0; CLK_DOMAINS_CONTROL_SIZE];
    store_u32(&mut control, PRIMARY_MASK_OFFSET, CONTROLLABLE_DOMAIN_MASK)?;
    driver
        .query_private_control(CLK_DOMAINS_GET_CONTROL, &mut control)
        .context("Could not read global clock-domain CONTROL")?;
    ensure!(
        load_u32(&control, PRIMARY_MASK_OFFSET)? == CONTROLLABLE_DOMAIN_MASK,
        "Unexpected controllable clock-domain mask returned by driver"
    );
    Ok(control)
}

fn measure_clock(driver: &DriverHandle, domain: NvidiaClockDomain) -> anyhow::Result<u32> {
    let mask = match domain {
        NvidiaClockDomain::Gpc => 0x0000_0001,
        NvidiaClockDomain::Xbar => 0x0000_0002,
        NvidiaClockDomain::Sys => 0x0000_0004,
        NvidiaClockDomain::Nvd => 0x0010_0000,
    };
    let mut params = vec![0; 8];
    store_u32(&mut params, 0, mask)?;
    driver
        .query_private_control(CLK_MEASURE_FREQ, &mut params)
        .with_context(|| format!("Could not measure {domain:?} clock"))?;
    load_u32(&params, 4)
}

fn set_and_verify_domain_control(driver: &DriverHandle, desired: &[u8]) -> anyhow::Result<()> {
    ensure!(
        desired.len() == CLK_DOMAINS_CONTROL_SIZE,
        "Unexpected clock-domain control write size: {:#x}",
        desired.len()
    );
    let mut submitted = desired.to_vec();
    driver
        .query_private_control(CLK_DOMAINS_SET_CONTROL, &mut submitted)
        .context("Clock-domain SET_CONTROL failed")?;
    let readback = get_domain_control(driver).context("Clock-domain readback failed after SET")?;
    ensure_control_equal(desired, &readback)
}

fn set_and_verify_vf_control(driver: &DriverHandle, desired: &[u8]) -> anyhow::Result<()> {
    ensure!(
        desired.len() == CLK_VF_POINTS_CONTROL_SIZE,
        "Unexpected V/F point control write size: {:#x}",
        desired.len()
    );
    validate_vf_control_records(desired)?;
    let mut submitted = desired.to_vec();
    driver
        .query_private_control(CLK_VF_POINTS_SET_CONTROL, &mut submitted)
        .context("V/F point SET_CONTROL failed")?;
    let readback =
        get_vf_control_with_mask(driver, desired).context("V/F point readback failed after SET")?;
    ensure_vf_control_equal(desired, &readback)
}

fn ensure_vf_control_equal(expected: &[u8], actual: &[u8]) -> anyhow::Result<()> {
    ensure!(
        expected.len() == CLK_VF_POINTS_CONTROL_SIZE && actual.len() == CLK_VF_POINTS_CONTROL_SIZE,
        "Unexpected V/F point control comparison sizes"
    );
    let mask_end = PRIMARY_MASK_OFFSET + PRIMARY_MASK_WORDS * 4;
    ensure!(
        expected[PRIMARY_MASK_OFFSET..mask_end] == actual[PRIMARY_MASK_OFFSET..mask_end],
        "V/F point readback mask differs from submitted mask"
    );
    for flat_index in active_primary_indices(expected)? {
        let record = CONTROL_RECORD_BASE + flat_index * CONTROL_RECORD_STRIDE;
        let expected_record = &expected[record..record + CONTROL_RECORD_STRIDE];
        let actual_record = &actual[record..record + CONTROL_RECORD_STRIDE];
        if expected_record != actual_record {
            let byte = expected_record
                .iter()
                .zip(actual_record)
                .position(|(expected, actual)| expected != actual)
                .unwrap_or_default();
            return Err(anyhow!(
                "V/F point readback differs at flat point {flat_index}, record byte 0x{byte:x}"
            ));
        }
    }
    Ok(())
}

fn set_and_verify_propagation_control(driver: &DriverHandle, desired: &[u8]) -> anyhow::Result<()> {
    ensure!(
        desired.len() == CLK_TOP_PROP_RELS_CONTROL_SIZE,
        "Unexpected propagation control write size"
    );
    let mut submitted = desired.to_vec();
    driver
        .query_private_control(CLK_TOP_PROP_RELS_SET_CONTROL, &mut submitted)
        .context("Propagation relation SET_CONTROL failed")?;
    let readback = get_propagation_control(driver)?;
    ensure_propagation_control_equal(desired, &readback)
}

fn ensure_propagation_control_equal(expected: &[u8], actual: &[u8]) -> anyhow::Result<()> {
    ensure!(
        expected.len() == CLK_TOP_PROP_RELS_CONTROL_SIZE
            && actual.len() == CLK_TOP_PROP_RELS_CONTROL_SIZE,
        "Unexpected propagation control comparison sizes"
    );
    ensure!(
        expected[..PROP_REL_CONTROL_HEADER_SIZE] == actual[..PROP_REL_CONTROL_HEADER_SIZE],
        "Propagation control header readback mismatch"
    );
    let valid_mask = load_u32(expected, PROP_REL_VALID_MASK_OFFSET)?;
    for index in 0..u32::BITS as usize {
        if valid_mask & (1 << index) == 0 {
            continue;
        }
        let record = PROP_REL_CONTROL_ENTRY_BASE + index * PROP_REL_CONTROL_ENTRY_STRIDE;
        ensure!(
            expected[record..record + PROP_REL_CONTROL_ENTRY_STRIDE]
                == actual[record..record + PROP_REL_CONTROL_ENTRY_STRIDE],
            "Propagation control readback mismatch at relation {index}"
        );
    }
    Ok(())
}

fn restore_control_preimages(
    driver: &DriverHandle,
    propagation_control: Option<&[u8]>,
    vf_control: Option<&[u8]>,
    domain_control: Option<&[u8]>,
) -> anyhow::Result<()> {
    let mut errors = Vec::new();
    if let Some(control) = propagation_control
        && let Err(err) = set_and_verify_propagation_control(driver, control)
    {
        errors.push(format!("propagation preimage: {err:#}"));
    }
    if let Some(control) = vf_control
        && let Err(err) = set_and_verify_vf_control(driver, control)
    {
        errors.push(format!("V/F preimage: {err:#}"));
    }
    if let Some(control) = domain_control
        && let Err(err) = set_and_verify_domain_control(driver, control)
    {
        errors.push(format!("domain preimage: {err:#}"));
    }
    ensure!(errors.is_empty(), "{}", errors.join("; "));
    Ok(())
}

fn ensure_control_equal(expected: &[u8], actual: &[u8]) -> anyhow::Result<()> {
    if expected == actual {
        return Ok(());
    }
    let mismatch = expected
        .iter()
        .zip(actual)
        .position(|(expected, actual)| expected != actual)
        .unwrap_or(expected.len().min(actual.len()));
    Err(anyhow!(
        "clock-domain readback differs from submitted full control block at byte 0x{mismatch:x}"
    ))
}

fn with_restore_result(
    original: &anyhow::Error,
    restore_result: anyhow::Result<()>,
) -> anyhow::Error {
    match restore_result {
        Ok(()) => anyhow!("{original:#}; the complete preimage was restored"),
        Err(restore_err) => {
            anyhow!("{original:#}; COMPLETE PREIMAGE RESTORE FAILED: {restore_err:#}")
        }
    }
}

pub(super) fn unavailable(
    mut contract: NvidiaPrivateApiContract,
    reason: String,
) -> NvidiaMultiDomainVfInfo {
    if contract.state != NvidiaPrivateApiState::Unsupported {
        contract.state = NvidiaPrivateApiState::ReadOnlyQuarantined;
    }
    contract.reason = Some(reason);
    NvidiaMultiDomainVfInfo {
        contract,
        read_timestamp_ms: now_ms(),
        domains: Vec::new(),
        gpc_to_xbar_propagation: None,
        ..Default::default()
    }
}

pub(super) fn inspect_contract(
    driver_version: Option<String>,
    vbios_version: Option<String>,
    pci_slot_name: &str,
) -> NvidiaPrivateApiContract {
    let nvidia_api_sha256 = sha256_file(Path::new("/usr/lib/libnvidia-api.so.1")).ok();
    let gsp_path = driver_version
        .as_ref()
        .map(|version| PathBuf::from(format!("/usr/lib/firmware/nvidia/{version}/gsp_ga10x.bin")));
    let gsp_firmware_sha256 = gsp_path.and_then(|path| sha256_file(&path).ok());

    let abi_mismatch = if driver_version.as_deref() != Some(VALIDATED_DRIVER_VERSION) {
        Some("driver version is outside the validated private ABI contract")
    } else if nvidia_api_sha256.as_deref() != Some(VALIDATED_NVIDIA_API_SHA256) {
        Some("libnvidia-api fingerprint changed")
    } else if gsp_firmware_sha256.as_deref() != Some(VALIDATED_GSP_SHA256) {
        Some("GSP firmware fingerprint changed")
    } else {
        None
    };
    // Do not touch the ROM gate when the private RM ABI itself is unknown.
    let vbios_rom_sha256 = abi_mismatch
        .is_none()
        .then(|| sha256_pci_rom(pci_slot_name).ok())
        .flatten();
    let quarantine_reason = if abi_mismatch.is_some() {
        None
    } else if vbios_version.as_deref() != Some(VALIDATED_VBIOS_VERSION) {
        Some("VBIOS version changed; read-only topology rediscovery is required")
    } else if vbios_rom_sha256
        .as_deref()
        .is_some_and(|hash| hash != VALIDATED_VBIOS_ROM_SHA256)
    {
        Some("live VBIOS ROM fingerprint changed; automatic apply is disabled")
    } else if vbios_rom_sha256.is_none() {
        Some("runtime ABI matched, but live VBIOS ROM SHA-256 could not be read")
    } else {
        None
    };

    NvidiaPrivateApiContract {
        state: if abi_mismatch.is_some() {
            NvidiaPrivateApiState::Unsupported
        } else if quarantine_reason.is_some() {
            NvidiaPrivateApiState::ReadOnlyQuarantined
        } else {
            NvidiaPrivateApiState::Verified
        },
        reason: abi_mismatch.or(quarantine_reason).map(str::to_owned),
        driver_version,
        vbios_version,
        vbios_rom_sha256,
        nvidia_api_sha256,
        gsp_firmware_sha256,
        propagation_topology_fingerprint: None,
    }
}

fn read_gpc_to_xbar_propagation(
    driver: &DriverHandle,
) -> anyhow::Result<(NvidiaGpcXbarPropagation, String)> {
    let mut topology_info = vec![0; CLK_PROP_TOPS_INFO_SIZE];
    driver
        .query_private_control(CLK_PROP_TOPS_GET_INFO, &mut topology_info)
        .context("Could not read clock propagation topology INFO")?;
    let mut topology_status = vec![0; CLK_PROP_TOPS_STATUS_SIZE];
    driver
        .query_private_control(CLK_PROP_TOPS_GET_STATUS, &mut topology_status)
        .context("Could not read active clock propagation topology STATUS")?;
    let mut topology_control = vec![0; CLK_PROP_TOPS_CONTROL_SIZE];
    driver
        .query_private_control(CLK_PROP_TOPS_GET_CONTROL, &mut topology_control)
        .context("Could not read clock propagation topology CONTROL")?;

    let mut relation_info = vec![0; CLK_TOP_PROP_RELS_INFO_SIZE];
    driver
        .query_private_control(CLK_TOP_PROP_RELS_GET_INFO, &mut relation_info)
        .context("Could not read clock propagation relation INFO")?;
    let mut relation_control = vec![0; CLK_TOP_PROP_RELS_CONTROL_SIZE];
    relation_control[..PROP_REL_CONTROL_HEADER_SIZE]
        .copy_from_slice(&relation_info[..PROP_REL_CONTROL_HEADER_SIZE]);
    driver
        .query_private_control(CLK_TOP_PROP_RELS_GET_CONTROL, &mut relation_control)
        .context("Could not read clock propagation relation CONTROL")?;

    parse_gpc_to_xbar_propagation(
        &topology_info,
        &topology_status,
        &topology_control,
        &relation_info,
        &relation_control,
    )
}

fn parse_gpc_to_xbar_propagation(
    topology_info: &[u8],
    topology_status: &[u8],
    topology_control: &[u8],
    relation_info: &[u8],
    relation_control: &[u8],
) -> anyhow::Result<(NvidiaGpcXbarPropagation, String)> {
    let active_topology_id = load_u8(topology_status, PROP_TOP_ACTIVE_ID_OFFSET)?;
    let override_topology_id = match load_u8(topology_control, PROP_TOP_ACTIVE_ID_OFFSET)? {
        PROP_TOP_AUTO_ID => None,
        id => Some(id),
    };
    let valid_topology_mask = load_u32(topology_info, PROP_TOP_VALID_MASK_OFFSET)?;
    let (topology_index, topology_record) = (0..u32::BITS as usize)
        .filter(|index| valid_topology_mask & (1 << index) != 0)
        .find_map(|index| {
            let start = PROP_TOP_ENTRY_BASE + index * PROP_TOP_ENTRY_STRIDE;
            let record = topology_info.get(start..start + PROP_TOP_ENTRY_STRIDE)?;
            (record.get(PROP_TOP_ID_OFFSET).copied()? == active_topology_id)
                .then_some((index, record))
        })
        .with_context(|| {
            format!(
                "active topology ID {active_topology_id} is absent from mask 0x{valid_topology_mask:08x}"
            )
        })?;
    let topology_relation_mask = load_u32(topology_record, PROP_TOP_REL_MASK_OFFSET)?;
    let gpc_to_xbar_path_offset = PROP_TOP_PATH_BASE
        + (usize::from(PROP_DOMAIN_GPC) * PROP_TOP_PATH_COLUMNS + usize::from(PROP_DOMAIN_XBAR))
            * 2;
    let relation_index = load_u16(topology_record, gpc_to_xbar_path_offset)?;
    ensure!(
        relation_index != u16::MAX && relation_index < 32,
        "active topology has no addressable GPC-to-XBAR relation"
    );
    let relation_bit = 1_u32 << relation_index;
    ensure!(
        topology_relation_mask & relation_bit != 0,
        "GPC-to-XBAR relation {relation_index} is not enabled by active topology"
    );
    let valid_relation_mask = load_u32(relation_info, PROP_REL_VALID_MASK_OFFSET)?;
    ensure!(
        valid_relation_mask & relation_bit != 0,
        "GPC-to-XBAR relation {relation_index} is absent from relation INFO"
    );

    let relation_info_start =
        PROP_REL_INFO_ENTRY_BASE + usize::from(relation_index) * PROP_REL_INFO_ENTRY_STRIDE;
    let relation_info_record = relation_info
        .get(relation_info_start..relation_info_start + PROP_REL_INFO_ENTRY_STRIDE)
        .context("GPC-to-XBAR relation INFO record exceeds payload")?;
    let relation_type = load_u8(relation_info_record, 0)?;
    let source_domain = load_u8(relation_info_record, 2)?;
    let target_domain = load_u8(relation_info_record, 3)?;
    ensure!(
        relation_type == PROP_REL_RATIO_TYPE
            && source_domain == PROP_DOMAIN_GPC
            && target_domain == PROP_DOMAIN_XBAR,
        "active first-hop relation {relation_index} is not the validated GPC-to-XBAR ratio relation"
    );
    let relation_control_start =
        PROP_REL_CONTROL_ENTRY_BASE + usize::from(relation_index) * PROP_REL_CONTROL_ENTRY_STRIDE;
    let ratio_u16_16 = load_u32(
        relation_control,
        relation_control_start + PROP_REL_RATIO_OFFSET,
    )?;

    let mut fingerprint = Sha256::new();
    fingerprint.update([active_topology_id]);
    fingerprint.update(topology_relation_mask.to_le_bytes());
    for source in 0..PROP_TOP_KNOWN_DOMAINS {
        for target in 0..PROP_TOP_KNOWN_DOMAINS {
            let path_offset =
                PROP_TOP_PATH_BASE + (source * PROP_TOP_PATH_COLUMNS + target) * size_of::<u16>();
            fingerprint.update(load_u16(topology_record, path_offset)?.to_le_bytes());
        }
    }
    fingerprint.update(relation_index.to_le_bytes());
    fingerprint.update([
        relation_type,
        source_domain,
        target_domain,
        load_u8(relation_info_record, 4)?,
    ]);

    Ok((
        NvidiaGpcXbarPropagation {
            topology_index: topology_index
                .try_into()
                .context("Propagation topology index exceeds schema")?,
            topology_id: active_topology_id,
            override_topology_id,
            topology_relation_mask,
            relation_index,
            relation_type,
            bidirectional: load_u8(relation_info_record, 4)? != 0,
            ratio_u16_16,
            validated_min_ratio_u16_16: Some(VALIDATED_PROP_RATIO_MIN_U16_16),
            validated_max_ratio_u16_16: Some(VALIDATED_PROP_RATIO_MAX_U16_16),
            physical_adoption_validated: false,
        },
        digest_hex(fingerprint),
    ))
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn sha256_pci_rom(pci_slot_name: &str) -> anyhow::Result<String> {
    let normalized_slot = pci_slot_name.split_once(':').map_or_else(
        || pci_slot_name.to_owned(),
        |(domain, rest)| {
            let domain = domain
                .get(domain.len().saturating_sub(4)..)
                .unwrap_or(domain);
            format!("{domain}:{rest}")
        },
    );
    let path = PathBuf::from(format!("/sys/bus/pci/devices/{normalized_slot}/rom"));

    set_pci_rom_enabled(&path, true)?;
    let _disable = DisableRom(&path);

    let file = File::open(&path)
        .with_context(|| format!("Could not open live VBIOS ROM {}", path.display()))?;
    let size = file.metadata()?.len();
    ensure!(
        (512..=16 * 1024 * 1024).contains(&size),
        "Unreasonable live VBIOS ROM size {size}"
    );

    let mut hasher = Sha256::new();
    let mut page = [0_u8; 4096];
    let mut offset = 0_u64;
    let mut reached_image_end = false;
    let mut image_bytes = 0_u64;
    while offset < size {
        let expected = usize::try_from((size - offset).min(page.len() as u64)).unwrap();
        page[..expected].fill(0);
        let count = if reached_image_end {
            0
        } else {
            file.read_at(&mut page[..expected], offset)
                .with_context(|| format!("Could not read live VBIOS ROM at offset 0x{offset:x}"))?
        };
        image_bytes += count as u64;
        reached_image_end |= count < expected;
        // The PCI ROM sysfs attribute reports the BAR aperture size, while a
        // positioned read reaches EOF at the end of the expansion-ROM image.
        // The validated fingerprint is the image zero-padded to that aperture.
        hasher.update(&page[..expected]);
        offset += expected as u64;
    }
    ensure!(
        image_bytes >= 512,
        "Live VBIOS ROM image is implausibly short"
    );
    Ok(digest_hex(hasher))
}

fn set_pci_rom_enabled(path: &Path, enabled: bool) -> anyhow::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .with_context(|| format!("Could not open PCI ROM control {}", path.display()))?;
    file.write_all(if enabled { b"1" } else { b"0" })?;
    Ok(())
}

fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("Could not open contract file {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(digest_hex(hasher))
}

fn digest_hex(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut output, "{byte:02x}").expect("writing to a String cannot fail");
    }
    output
}

fn discover_voltage_runs(info: &[u8]) -> anyhow::Result<Vec<Vec<usize>>> {
    let active = active_primary_indices(info)?;
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut previous_voltage = None;
    for flat_index in active {
        let record = INFO_RECORD_BASE + flat_index * INFO_RECORD_STRIDE;
        let marker = load_u32(info, record)? & 0xffff;
        if marker != u32::from(VOLTAGE_POINT_MARKER) {
            previous_voltage = None;
            continue;
        }
        let voltage = load_u32(info, record + INFO_SOURCE_VOLTAGE_OFFSET)?;

        match runs.last_mut() {
            Some(run)
                if run.last().is_some_and(|last| *last + 1 == flat_index)
                    && previous_voltage.is_some_and(|previous| voltage >= previous) =>
            {
                run.push(flat_index);
            }
            _ => runs.push(vec![flat_index]),
        }
        previous_voltage = Some(voltage);
    }
    ensure!(
        !runs.is_empty(),
        "Global V/F INFO has no voltage-point banks"
    );
    Ok(runs)
}

fn active_primary_indices(info: &[u8]) -> anyhow::Result<Vec<usize>> {
    let mut indices = Vec::new();
    for word_index in 0..PRIMARY_MASK_WORDS {
        let word = load_u32(info, PRIMARY_MASK_OFFSET + word_index * 4)?;
        for bit in 0..32 {
            if word & (1 << bit) != 0 {
                indices.push(word_index * 32 + bit);
            }
        }
    }
    Ok(indices)
}

fn parse_domains(
    status: &[u8],
    control: &[u8],
    domain_info: &[u8],
    domain_control: &[u8],
    runs: &[Vec<usize>],
) -> anyhow::Result<Vec<NvidiaVfDomain>> {
    let mut domains = Vec::with_capacity(DOMAIN_LAYOUT.len());
    for ((domain, domain_index, voltage_rail), run) in DOMAIN_LAYOUT.into_iter().zip(runs.iter()) {
        let domain_info_base = DOMAIN_INFO_HEADER_SIZE + domain_index * DOMAIN_INFO_STRIDE;
        let domain_base = DOMAIN_HEADER_SIZE + domain_index * DOMAIN_STRIDE;
        let mut points = Vec::with_capacity(run.len());
        for (index, &flat_index) in run.iter().enumerate() {
            let status_record = STATUS_RECORD_BASE + flat_index * STATUS_RECORD_STRIDE;
            let control_record = CONTROL_RECORD_BASE + flat_index * CONTROL_RECORD_STRIDE;
            ensure!(
                load_u32(status, status_record + STATUS_TYPE_OFFSET)? & 0xffff
                    == u32::from(VOLTAGE_POINT_MARKER),
                "Unexpected STATUS type at flat V/F point {flat_index}"
            );
            ensure!(
                load_u8(control, control_record + CONTROL_TYPE_OFFSET)?
                    == VOLTAGE_POINT_CONTROL_TYPE,
                "Unexpected CONTROL type at flat V/F point {flat_index}"
            );

            points.push(NvidiaDomainVfPoint {
                index: index.try_into().context("Too many native V/F points")?,
                flat_index: flat_index
                    .try_into()
                    .context("Flat V/F point index exceeds schema")?,
                source_base_freq_khz: fixed_16_16_mhz_to_khz(load_u32(
                    status,
                    status_record + STATUS_SOURCE_BASE_FREQ_OFFSET,
                )?)?,
                effective_freq_khz: load_u32(status, status_record + STATUS_EFFECTIVE_FREQ_OFFSET)?
                    .checked_mul(1000)
                    .context("Effective V/F frequency exceeds schema")?,
                effective_voltage_uv: load_u32(
                    status,
                    status_record + STATUS_EFFECTIVE_VOLTAGE_OFFSET,
                )?,
                source_voltage_uv: load_u32(status, status_record + STATUS_SOURCE_VOLTAGE_OFFSET)?,
                total_freq_offset_khz: load_i32(status, status_record + STATUS_TOTAL_FREQ_OFFSET)?,
                total_voltage_offset_uv: load_i32(
                    status,
                    status_record + STATUS_TOTAL_VOLTAGE_OFFSET,
                )?,
                control_freq_offset_khz: load_i32(control, control_record + CONTROL_FREQ_OFFSET)?,
            });
        }

        domains.push(NvidiaVfDomain {
            domain,
            clock_offset_min_khz: Some(
                i32::from(load_i16(
                    domain_info,
                    domain_info_base + DOMAIN_INFO_MIN_OFFSET_MHZ,
                )?)
                .checked_mul(1000)
                .context("Minimum domain offset exceeds schema")?,
            ),
            clock_offset_max_khz: Some(
                i32::from(load_i16(
                    domain_info,
                    domain_info_base + DOMAIN_INFO_MAX_OFFSET_MHZ,
                )?)
                .checked_mul(1000)
                .context("Maximum domain offset exceeds schema")?,
            ),
            factory_clock_offset_khz: Some(load_i32(
                domain_info,
                domain_info_base + DOMAIN_INFO_FACTORY_OFFSET_KHZ,
            )?),
            clock_offset_khz: Some(load_i32(domain_control, domain_base + DOMAIN_FREQ_OFFSET)?),
            measured_clock_khz: None,
            voltage_rail: Some(voltage_rail),
            voltage_offset_uv: Some(load_i32(
                domain_control,
                domain_base + DOMAIN_RAIL_OFFSET_BASE + usize::from(voltage_rail) * 4,
            )?),
            voltage_offset_min_uv: None,
            voltage_offset_max_uv: None,
            voltage_offset_validated_min_uv: (voltage_rail == 1)
                .then_some(VALIDATED_MSVDD_OFFSET_MIN_UV),
            voltage_offset_validated_max_uv: (voltage_rail == 1)
                .then_some(VALIDATED_MSVDD_OFFSET_MAX_UV),
            point_offset_validated_min_khz: matches!(
                domain,
                NvidiaClockDomain::Xbar | NvidiaClockDomain::Sys
            )
            .then_some(VALIDATED_POINT_OFFSET_MIN_KHZ),
            point_offset_validated_max_khz: matches!(
                domain,
                NvidiaClockDomain::Xbar | NvidiaClockDomain::Sys
            )
            .then_some(VALIDATED_POINT_OFFSET_MAX_KHZ),
            points,
        });
    }
    Ok(domains)
}

fn fixed_16_16_mhz_to_khz(raw: u32) -> anyhow::Result<u32> {
    let khz = (u64::from(raw) * 1000 + (1 << 15)) >> 16;
    khz.try_into()
        .context("Source V/F frequency exceeds schema")
}

fn domain_layout(domain: NvidiaClockDomain) -> Option<(NvidiaClockDomain, usize, u8)> {
    DOMAIN_LAYOUT
        .into_iter()
        .find(|(candidate, _, _)| *candidate == domain)
}

fn set_mask_bit(buffer: &mut [u8], index: usize) -> anyhow::Result<()> {
    ensure!(
        index < PRIMARY_MASK_WORDS * 32,
        "V/F point index exceeds primary mask"
    );
    let offset = PRIMARY_MASK_OFFSET + (index / 32) * 4;
    let word = load_u32(buffer, offset)? | (1 << (index % 32));
    store_u32(buffer, offset, word)
}

fn load_u8(buffer: &[u8], offset: usize) -> anyhow::Result<u8> {
    buffer
        .get(offset)
        .copied()
        .with_context(|| format!("Private Nvidia payload ended before offset 0x{offset:x}"))
}

fn load_u32(buffer: &[u8], offset: usize) -> anyhow::Result<u32> {
    let bytes: [u8; 4] = buffer
        .get(offset..offset + 4)
        .with_context(|| format!("Private Nvidia payload ended before offset 0x{offset:x}"))?
        .try_into()
        .expect("slice length checked");
    Ok(u32::from_ne_bytes(bytes))
}

fn load_u16(buffer: &[u8], offset: usize) -> anyhow::Result<u16> {
    let bytes = buffer
        .get(offset..offset + 2)
        .with_context(|| format!("Private Nvidia payload ended before offset 0x{offset:x}"))?;
    Ok(u16::from_le_bytes(bytes.try_into().unwrap()))
}

fn load_i16(buffer: &[u8], offset: usize) -> anyhow::Result<i16> {
    let bytes = buffer
        .get(offset..offset + 2)
        .with_context(|| format!("Private Nvidia payload ended before offset 0x{offset:x}"))?;
    Ok(i16::from_le_bytes(bytes.try_into().unwrap()))
}

fn load_i32(buffer: &[u8], offset: usize) -> anyhow::Result<i32> {
    Ok(load_u32(buffer, offset)?.cast_signed())
}

fn store_u32(buffer: &mut [u8], offset: usize, value: u32) -> anyhow::Result<()> {
    let target = buffer
        .get_mut(offset..offset + 4)
        .with_context(|| format!("Private Nvidia payload ended before offset 0x{offset:x}"))?;
    target.copy_from_slice(&value.to_ne_bytes());
    Ok(())
}

fn store_i32(buffer: &mut [u8], offset: usize, value: i32) -> anyhow::Result<()> {
    store_u32(buffer, offset, value.cast_unsigned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bindings::nvidia::NvPhysicalGpuHandle, server::gpu_controller::nvidia::nvapi::NvApi,
    };
    use lact_schema::NvidiaVoltageRailStatus;
    use nvml_wrapper::Nvml;

    #[test]
    fn point_banks_are_discovered_from_the_runtime_mask() {
        let mut info = vec![0; CLK_VF_POINTS_INFO_SIZE];
        for index in [0, 1, 2, 5, 6, 7, 10, 11, 12, 15, 16, 17, 20, 21, 22] {
            set_mask_bit(&mut info, index).unwrap();
            store_u32(
                &mut info,
                INFO_RECORD_BASE + index * INFO_RECORD_STRIDE,
                u32::from(VOLTAGE_POINT_MARKER),
            )
            .unwrap();
        }

        assert_eq!(
            discover_voltage_runs(&info).unwrap(),
            vec![
                vec![0, 1, 2],
                vec![5, 6, 7],
                vec![10, 11, 12],
                vec![15, 16, 17],
                vec![20, 21, 22],
            ]
        );
    }

    #[test]
    fn mask_bounds_are_checked() {
        let mut buffer = vec![0; 0x104];
        assert!(set_mask_bit(&mut buffer, PRIMARY_MASK_WORDS * 32).is_err());
    }

    #[test]
    fn fixed_point_frequency_is_preserved_in_khz() {
        assert_eq!(fixed_16_16_mhz_to_khz(180 << 16).unwrap(), 180_000);
        assert_eq!(
            fixed_16_16_mhz_to_khz((487 << 16) | 0x8000).unwrap(),
            487_500
        );
    }

    #[test]
    fn active_gpc_to_xbar_ratio_is_selected_by_topology_id_and_path() {
        let mut topology_info = vec![0; CLK_PROP_TOPS_INFO_SIZE];
        let topology_index = 5;
        let topology_start = PROP_TOP_ENTRY_BASE + topology_index * PROP_TOP_ENTRY_STRIDE;
        store_u32(
            &mut topology_info,
            PROP_TOP_VALID_MASK_OFFSET,
            1 << topology_index,
        )
        .unwrap();
        topology_info[topology_start + PROP_TOP_ID_OFFSET] = 7;
        store_u32(
            &mut topology_info,
            topology_start + PROP_TOP_REL_MASK_OFFSET,
            1,
        )
        .unwrap();
        let path = topology_start
            + PROP_TOP_PATH_BASE
            + (usize::from(PROP_DOMAIN_GPC) * PROP_TOP_PATH_COLUMNS
                + usize::from(PROP_DOMAIN_XBAR))
                * 2;
        topology_info[path..path + 2].copy_from_slice(&0_u16.to_le_bytes());

        let mut topology_status = vec![0; CLK_PROP_TOPS_STATUS_SIZE];
        topology_status[PROP_TOP_ACTIVE_ID_OFFSET] = 7;
        let mut topology_control = vec![0; CLK_PROP_TOPS_CONTROL_SIZE];
        topology_control[PROP_TOP_ACTIVE_ID_OFFSET] = PROP_TOP_AUTO_ID;

        let mut relation_info = vec![0; CLK_TOP_PROP_RELS_INFO_SIZE];
        store_u32(&mut relation_info, PROP_REL_VALID_MASK_OFFSET, 1).unwrap();
        relation_info[PROP_REL_INFO_ENTRY_BASE] = PROP_REL_RATIO_TYPE;
        relation_info[PROP_REL_INFO_ENTRY_BASE + 2] = PROP_DOMAIN_GPC;
        relation_info[PROP_REL_INFO_ENTRY_BASE + 3] = PROP_DOMAIN_XBAR;
        relation_info[PROP_REL_INFO_ENTRY_BASE + 4] = 1;
        let mut relation_control = vec![0; CLK_TOP_PROP_RELS_CONTROL_SIZE];
        store_u32(
            &mut relation_control,
            PROP_REL_CONTROL_ENTRY_BASE + PROP_REL_RATIO_OFFSET,
            0x0000_e660,
        )
        .unwrap();

        let (propagation, fingerprint) = parse_gpc_to_xbar_propagation(
            &topology_info,
            &topology_status,
            &topology_control,
            &relation_info,
            &relation_control,
        )
        .unwrap();
        assert_eq!(propagation.topology_index, 5);
        assert_eq!(propagation.topology_id, 7);
        assert_eq!(propagation.override_topology_id, None);
        assert_eq!(propagation.relation_index, 0);
        assert_eq!(propagation.ratio_u16_16, 0x0000_e660);
        assert_eq!(fingerprint.len(), 64);

        relation_info[PROP_REL_INFO_ENTRY_BASE + 3] = PROP_DOMAIN_GPC;
        assert!(
            parse_gpc_to_xbar_propagation(
                &topology_info,
                &topology_status,
                &topology_control,
                &relation_info,
                &relation_control,
            )
            .is_err()
        );
    }

    #[test]
    fn propagation_plan_changes_only_the_active_ratio_and_checks_envelope() {
        let mut before = vec![0; CLK_TOP_PROP_RELS_CONTROL_SIZE];
        store_u32(&mut before, PROP_REL_VALID_MASK_OFFSET, 1).unwrap();
        let ratio_offset = PROP_REL_CONTROL_ENTRY_BASE + PROP_REL_RATIO_OFFSET;
        store_u32(&mut before, ratio_offset, 0x0000_e660).unwrap();
        let runtime = NvidiaMultiDomainVfInfo {
            gpc_to_xbar_propagation: Some(NvidiaGpcXbarPropagation {
                relation_index: 0,
                relation_type: PROP_REL_RATIO_TYPE,
                ratio_u16_16: 0x0000_e660,
                validated_min_ratio_u16_16: Some(VALIDATED_PROP_RATIO_MIN_U16_16),
                validated_max_ratio_u16_16: Some(VALIDATED_PROP_RATIO_MAX_U16_16),
                physical_adoption_validated: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut config = BlackwellControlConfiguration {
            gpc_to_xbar_ratio_u16_16: Some(VALIDATED_PROP_RATIO_MIN_U16_16),
            ..Default::default()
        };
        assert!(
            compile_propagation_control(&before, &runtime, &config)
                .unwrap_err()
                .to_string()
                .contains("explicit experimental opt-in")
        );
        config.allow_unverified_propagation_control = true;
        let desired = compile_propagation_control(&before, &runtime, &config).unwrap();
        assert_eq!(
            load_u32(&desired, ratio_offset).unwrap(),
            VALIDATED_PROP_RATIO_MIN_U16_16
        );
        for index in 0..before.len() {
            if !(ratio_offset..ratio_offset + 4).contains(&index) {
                assert_eq!(before[index], desired[index]);
            }
        }

        config.gpc_to_xbar_ratio_u16_16 = Some(VALIDATED_PROP_RATIO_MAX_U16_16 + 1);
        assert!(
            compile_propagation_control(&before, &runtime, &config)
                .unwrap_err()
                .to_string()
                .contains("experimental envelope")
        );
    }

    fn domain_frequency_fixture() -> (Vec<u8>, NvidiaMultiDomainVfInfo) {
        let mut control = vec![0xa5; CLK_DOMAINS_CONTROL_SIZE];
        store_u32(&mut control, PRIMARY_MASK_OFFSET, CONTROLLABLE_DOMAIN_MASK).unwrap();
        let domain = |domain| NvidiaVfDomain {
            domain,
            clock_offset_min_khz: Some(-1_000_000),
            clock_offset_max_khz: Some(1_000_000),
            factory_clock_offset_khz: None,
            clock_offset_khz: Some(0),
            measured_clock_khz: None,
            voltage_rail: Some(1),
            voltage_offset_uv: Some(0),
            voltage_offset_min_uv: None,
            voltage_offset_max_uv: None,
            voltage_offset_validated_min_uv: Some(VALIDATED_MSVDD_OFFSET_MIN_UV),
            voltage_offset_validated_max_uv: Some(VALIDATED_MSVDD_OFFSET_MAX_UV),
            point_offset_validated_min_khz: Some(VALIDATED_POINT_OFFSET_MIN_KHZ),
            point_offset_validated_max_khz: Some(VALIDATED_POINT_OFFSET_MAX_KHZ),
            points: Vec::new(),
        };
        let runtime = NvidiaMultiDomainVfInfo {
            domains: vec![
                domain(NvidiaClockDomain::Xbar),
                domain(NvidiaClockDomain::Sys),
                domain(NvidiaClockDomain::Nvd),
            ],
            ..Default::default()
        };
        (control, runtime)
    }

    fn vf_control_fixture() -> (Vec<u8>, NvidiaMultiDomainVfInfo) {
        let (_, mut runtime) = domain_frequency_fixture();
        let mut control = vec![0; CLK_VF_POINTS_CONTROL_SIZE];
        for (domain, first) in [
            (NvidiaClockDomain::Xbar, 127_usize),
            (NvidiaClockDomain::Sys, 259_usize),
        ] {
            let snapshot = runtime
                .domains
                .iter_mut()
                .find(|candidate| candidate.domain == domain)
                .unwrap();
            snapshot.points = (0..127)
                .map(|index| NvidiaDomainVfPoint {
                    index,
                    flat_index: u16::try_from(first + usize::from(index)).unwrap(),
                    source_base_freq_khz: 1_000_000 + u32::from(index) * 5_000,
                    effective_freq_khz: 1_000_000 + u32::from(index) * 5_000,
                    effective_voltage_uv: 450_000 + u32::from(index) * 5_000,
                    source_voltage_uv: 450_000 + u32::from(index) * 5_000,
                    ..Default::default()
                })
                .collect();
            for point in &snapshot.points {
                let flat_index = usize::from(point.flat_index);
                set_mask_bit(&mut control, flat_index).unwrap();
                let record = CONTROL_RECORD_BASE + flat_index * CONTROL_RECORD_STRIDE;
                control[record + CONTROL_TYPE_OFFSET] = VOLTAGE_POINT_CONTROL_TYPE;
            }
        }
        (control, runtime)
    }

    #[test]
    fn domain_frequency_plan_changes_only_xbar_and_sys_fields() {
        let (before, runtime) = domain_frequency_fixture();
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .frequency_offset_khz = Some(60_000);
        config
            .domains
            .entry(NvidiaClockDomain::Sys)
            .or_default()
            .frequency_offset_khz = Some(-15_000);
        let nvd = config.domains.entry(NvidiaClockDomain::Nvd).or_default();
        nvd.frequency_offset_khz = Some(999_000);
        nvd.point_offsets_khz.insert(17, 30_000);
        config.gpc_to_xbar_ratio_u16_16 = Some(0x0001_0000);

        let desired = compile_domain_control(&before, &runtime, &config).unwrap();
        let xbar_base = DOMAIN_HEADER_SIZE + DOMAIN_STRIDE;
        let sys_base = DOMAIN_HEADER_SIZE + 3 * DOMAIN_STRIDE;
        assert_eq!(desired[xbar_base + DOMAIN_FREQ_MODE], 0);
        assert_eq!(
            load_i32(&desired, xbar_base + DOMAIN_FREQ_OFFSET).unwrap(),
            60_000
        );
        assert_eq!(desired[sys_base + DOMAIN_FREQ_MODE], 0);
        assert_eq!(
            load_i32(&desired, sys_base + DOMAIN_FREQ_OFFSET).unwrap(),
            -15_000
        );

        for index in 0..before.len() {
            let xbar_fields = [
                xbar_base + DOMAIN_FREQ_MODE,
                xbar_base + DOMAIN_FREQ_OFFSET,
                xbar_base + DOMAIN_FREQ_OFFSET + 1,
                xbar_base + DOMAIN_FREQ_OFFSET + 2,
                xbar_base + DOMAIN_FREQ_OFFSET + 3,
            ];
            let sys_fields = [
                sys_base + DOMAIN_FREQ_MODE,
                sys_base + DOMAIN_FREQ_OFFSET,
                sys_base + DOMAIN_FREQ_OFFSET + 1,
                sys_base + DOMAIN_FREQ_OFFSET + 2,
                sys_base + DOMAIN_FREQ_OFFSET + 3,
            ];
            if !xbar_fields.contains(&index) && !sys_fields.contains(&index) {
                assert_eq!(desired[index], before[index], "changed byte 0x{index:x}");
            }
        }
    }

    #[test]
    fn domain_frequency_plan_rejects_values_outside_fresh_info_range() {
        let (before, runtime) = domain_frequency_fixture();
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .frequency_offset_khz = Some(1_000_001);

        let err = compile_domain_control(&before, &runtime, &config).unwrap_err();
        assert!(err.to_string().contains("outside fresh range"));
    }

    #[test]
    fn composite_msvdd_plan_changes_only_three_rail_one_fields() {
        let (before, runtime) = domain_frequency_fixture();
        let mut config = BlackwellControlConfiguration::default();
        config.set_composite_msvdd_offset(VALIDATED_MSVDD_OFFSET_MAX_UV);

        let desired = compile_domain_control(&before, &runtime, &config).unwrap();
        let changed_offsets = [0x90, 0x110, 0x150];
        for offset in changed_offsets {
            assert_eq!(
                load_i32(&desired, offset).unwrap(),
                VALIDATED_MSVDD_OFFSET_MAX_UV
            );
        }
        for index in 0..before.len() {
            let is_voltage_field = changed_offsets
                .iter()
                .any(|offset| (*offset..*offset + 4).contains(&index));
            if !is_voltage_field {
                assert_eq!(desired[index], before[index], "changed byte 0x{index:x}");
            }
        }
    }

    #[test]
    fn composite_msvdd_plan_rejects_partial_mixed_and_outside_requests() {
        let (before, runtime) = domain_frequency_fixture();
        let mut partial = BlackwellControlConfiguration::default();
        partial
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .msvdd_offset_uv = Some(1_000);
        assert!(
            compile_domain_control(&before, &runtime, &partial)
                .unwrap_err()
                .to_string()
                .contains("requires XBAR, SYS and NVD")
        );

        let mut mixed = BlackwellControlConfiguration::default();
        mixed.set_composite_msvdd_offset(VALIDATED_MSVDD_OFFSET_MAX_UV);
        mixed
            .domains
            .get_mut(&NvidiaClockDomain::Nvd)
            .unwrap()
            .msvdd_offset_uv = Some(0);
        assert!(
            compile_domain_control(&before, &runtime, &mixed)
                .unwrap_err()
                .to_string()
                .contains("one common")
        );

        let mut outside = BlackwellControlConfiguration::default();
        outside.set_composite_msvdd_offset(VALIDATED_MSVDD_OFFSET_MAX_UV + 1);
        assert!(
            compile_domain_control(&before, &runtime, &outside)
                .unwrap_err()
                .to_string()
                .contains("experimental envelope")
        );
    }

    #[test]
    fn combined_frequency_and_msvdd_plan_is_one_minimal_control_block() {
        let (before, runtime) = domain_frequency_fixture();
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .frequency_offset_khz = Some(15_000);
        config
            .domains
            .entry(NvidiaClockDomain::Sys)
            .or_default()
            .frequency_offset_khz = Some(-15_000);
        config.set_composite_msvdd_offset(1_000);

        let desired = compile_domain_control(&before, &runtime, &config).unwrap();
        let xbar_base = DOMAIN_HEADER_SIZE + DOMAIN_STRIDE;
        let sys_base = DOMAIN_HEADER_SIZE + 3 * DOMAIN_STRIDE;
        assert_eq!(desired[xbar_base + DOMAIN_FREQ_MODE], 0);
        assert_eq!(
            load_i32(&desired, xbar_base + DOMAIN_FREQ_OFFSET).unwrap(),
            15_000
        );
        assert_eq!(desired[sys_base + DOMAIN_FREQ_MODE], 0);
        assert_eq!(
            load_i32(&desired, sys_base + DOMAIN_FREQ_OFFSET).unwrap(),
            -15_000
        );
        for offset in [0x90, 0x110, 0x150] {
            assert_eq!(load_i32(&desired, offset).unwrap(), 1_000);
        }
    }

    #[test]
    fn vf_point_plan_changes_only_requested_xbar_and_sys_records() {
        let (before, runtime) = vf_control_fixture();
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .point_offsets_khz
            .insert(0, VALIDATED_POINT_OFFSET_MAX_KHZ);
        config
            .domains
            .entry(NvidiaClockDomain::Sys)
            .or_default()
            .point_offsets_khz
            .insert(126, VALIDATED_POINT_OFFSET_MIN_KHZ);

        let desired = compile_vf_control(&before, &runtime, &config).unwrap();
        let xbar_offset = CONTROL_RECORD_BASE + 127 * CONTROL_RECORD_STRIDE + CONTROL_FREQ_OFFSET;
        let sys_offset = CONTROL_RECORD_BASE + 385 * CONTROL_RECORD_STRIDE + CONTROL_FREQ_OFFSET;
        assert_eq!(
            load_i32(&desired, xbar_offset).unwrap(),
            VALIDATED_POINT_OFFSET_MAX_KHZ
        );
        assert_eq!(
            load_i32(&desired, sys_offset).unwrap(),
            VALIDATED_POINT_OFFSET_MIN_KHZ
        );
        for index in 0..before.len() {
            let changed = [xbar_offset, sys_offset]
                .iter()
                .any(|offset| (*offset..*offset + 4).contains(&index));
            if !changed {
                assert_eq!(desired[index], before[index], "changed byte 0x{index:x}");
            }
        }
    }

    #[test]
    fn vf_point_plan_can_explicitly_clear_a_sparse_nonzero_point() {
        let (mut before, mut runtime) = vf_control_fixture();
        let point = &mut runtime
            .domains
            .iter_mut()
            .find(|domain| domain.domain == NvidiaClockDomain::Xbar)
            .unwrap()
            .points[17];
        point.control_freq_offset_khz = 15_000;
        let record = CONTROL_RECORD_BASE
            + usize::from(point.flat_index) * CONTROL_RECORD_STRIDE
            + CONTROL_FREQ_OFFSET;
        store_i32(&mut before, record, 15_000).unwrap();
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .point_offsets_khz
            .insert(17, 0);

        let desired = compile_vf_control(&before, &runtime, &config).unwrap();
        assert_eq!(load_i32(&desired, record).unwrap(), 0);
    }

    #[test]
    fn vf_point_plan_rejects_unknown_points_and_unvalidated_offsets() {
        let (before, runtime) = vf_control_fixture();
        let mut outside = BlackwellControlConfiguration::default();
        outside
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .point_offsets_khz
            .insert(0, 1_000_001);
        assert!(
            compile_vf_control(&before, &runtime, &outside)
                .unwrap_err()
                .to_string()
                .contains("experimental envelope")
        );

        let mut unknown = BlackwellControlConfiguration::default();
        unknown
            .domains
            .entry(NvidiaClockDomain::Sys)
            .or_default()
            .point_offsets_khz
            .insert(127, 0);
        assert!(
            compile_vf_control(&before, &runtime, &unknown)
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );
    }

    #[test]
    fn vf_point_plan_rejects_a_control_that_would_make_the_fresh_raw_frequency_negative() {
        let (before, mut runtime) = vf_control_fixture();
        runtime
            .domains
            .iter_mut()
            .find(|domain| domain.domain == NvidiaClockDomain::Xbar)
            .unwrap()
            .points[0]
            .source_base_freq_khz = 200_000;
        let mut config = BlackwellControlConfiguration::default();
        config
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default()
            .point_offsets_khz
            .insert(0, VALIDATED_POINT_OFFSET_MIN_KHZ);

        let err = compile_vf_control(&before, &runtime, &config).unwrap_err();
        assert!(
            err.to_string()
                .contains("invalid raw frequency -800000 kHz")
        );
    }

    #[test]
    fn full_control_readback_mismatch_reports_first_byte() {
        let expected = vec![0_u8; CLK_DOMAINS_CONTROL_SIZE];
        let mut actual = expected.clone();
        actual[0x88] = 1;
        let err = ensure_control_equal(&expected, &actual).unwrap_err();
        assert!(err.to_string().contains("byte 0x88"));
    }

    #[test]
    fn restore_check_ignores_dynamic_status_but_not_control_changes() {
        let (_, runtime) = domain_frequency_fixture();
        let mut before = runtime.domains[0].clone();
        before.points.push(NvidiaDomainVfPoint {
            index: 0,
            flat_index: 127,
            source_base_freq_khz: 2_000_000,
            effective_freq_khz: 2_045_000,
            effective_voltage_uv: 900_000,
            total_freq_offset_khz: 45_000,
            ..Default::default()
        });
        let mut dynamic = before.clone();
        dynamic.measured_clock_khz = Some(2_400_000);
        dynamic.points[0].source_base_freq_khz += 15_000;
        dynamic.points[0].effective_freq_khz += 15_000;
        dynamic.points[0].effective_voltage_uv += 5_000;
        dynamic.points[0].total_freq_offset_khz += 15_000;
        ensure_restored_domain_controls_equal(&before, &dynamic).unwrap();

        let mut changed_point_control = dynamic.clone();
        changed_point_control.points[0].control_freq_offset_khz += 15_000;
        assert!(ensure_restored_domain_controls_equal(&before, &changed_point_control).is_err());

        let mut changed_domain_control = dynamic;
        changed_domain_control.clock_offset_khz = Some(15_000);
        assert!(ensure_restored_domain_controls_equal(&before, &changed_domain_control).is_err());
    }

    #[test]
    #[ignore = "requires a locally validated Blackwell GPU and performs private read-only RM controls"]
    fn live_multi_domain_read_smoke() {
        let nvml = Nvml::init().unwrap();
        let device = nvml.device_by_index(0).unwrap();
        let driver = DriverHandle::open(device.minor_number().unwrap()).unwrap();
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &device.pci_info().unwrap().bus_id,
        );
        let info = read(&driver, contract).unwrap();
        assert_ne!(info.contract.state, NvidiaPrivateApiState::Unsupported);
        assert_eq!(info.domains.len(), 4);
        let propagation = info.gpc_to_xbar_propagation.as_ref().unwrap();
        eprintln!(
            "propagation: topology_index={} topology_id={} override={:?} relation={} type={} ratio_raw=0x{:08x} ratio={:.9}",
            propagation.topology_index,
            propagation.topology_id,
            propagation.override_topology_id,
            propagation.relation_index,
            propagation.relation_type,
            propagation.ratio_u16_16,
            f64::from(propagation.ratio_u16_16) / 65_536.0,
        );
        for domain in &info.domains {
            let first = domain.points.first().unwrap();
            let last = domain.points.last().unwrap();
            eprintln!(
                "{:?}: points={} flat={}..{} effective={}MHz@{}mV..{}MHz@{}mV domain_offset={}kHz measured={}kHz rail{}={}uV",
                domain.domain,
                domain.points.len(),
                first.flat_index,
                last.flat_index,
                first.effective_freq_khz / 1000,
                first.effective_voltage_uv / 1000,
                last.effective_freq_khz / 1000,
                last.effective_voltage_uv / 1000,
                domain.clock_offset_khz.unwrap_or_default(),
                domain.measured_clock_khz.unwrap_or_default(),
                domain.voltage_rail.unwrap_or_default(),
                domain.voltage_offset_uv.unwrap_or_default(),
            );
        }
    }

    #[test]
    #[ignore = "requires explicit LACT_ALLOW_BLACKWELL_SET_TEST=1 and performs restored private SETs"]
    fn live_xbar_sys_domain_frequency_transactions() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_SET_TEST").as_deref() != Ok("1") {
            eprintln!("skipped: set LACT_ALLOW_BLACKWELL_SET_TEST=1 to authorize private SETs");
            return Ok(());
        }

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let pci = device.pci_info()?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &pci.bus_id,
        );
        ensure!(
            contract.state == NvidiaPrivateApiState::Verified,
            "live write contract is not verified: {:?}: {}",
            contract.state,
            contract.reason.as_deref().unwrap_or("no reason")
        );
        let bus = pci
            .bus_id
            .split(':')
            .nth(1)
            .context("NVML PCI bus ID has no bus component")?;
        let bus = u32::from_str_radix(bus, 16)?;
        let nvapi = NvApi::new()?;
        let nvapi_handle = nvapi
            .find_matching_gpu(bus)?
            .context("NvAPI has no GPU matching the NVML bus")?;
        let receipt_dir = std::env::var("LACT_BLACKWELL_TEST_RECEIPT_DIR")
            .context("LACT_BLACKWELL_TEST_RECEIPT_DIR is required for live SET tests")?;
        let receipt_dir = PathBuf::from(receipt_dir);
        ensure!(receipt_dir.is_dir(), "receipt directory does not exist");
        let original_control = get_domain_control(&driver)?;
        std::fs::write(
            receipt_dir.join("domain-control-original.bin"),
            &original_control,
        )?;

        for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
            live_domain_frequency_transaction(
                &driver,
                &nvapi,
                nvapi_handle,
                contract.clone(),
                domain,
                &receipt_dir,
            )?;
        }
        let final_control = get_domain_control(&driver)?;
        std::fs::write(receipt_dir.join("domain-control-final.bin"), &final_control)?;
        ensure_control_equal(&original_control, &final_control)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires explicit LACT_ALLOW_BLACKWELL_MSVDD_SET_TEST=1 and performs restored private voltage SETs"]
    fn live_composite_msvdd_transactions() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_MSVDD_SET_TEST").as_deref() != Ok("1") {
            eprintln!(
                "skipped: set LACT_ALLOW_BLACKWELL_MSVDD_SET_TEST=1 to authorize private voltage SETs"
            );
            return Ok(());
        }

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let pci = device.pci_info()?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &pci.bus_id,
        );
        ensure!(
            contract.state == NvidiaPrivateApiState::Verified,
            "live MSVDD write contract is not verified: {:?}: {}",
            contract.state,
            contract.reason.as_deref().unwrap_or("no reason")
        );
        let bus = pci
            .bus_id
            .split(':')
            .nth(1)
            .context("NVML PCI bus ID has no bus component")?;
        let bus = u32::from_str_radix(bus, 16)?;
        let nvapi = NvApi::new()?;
        let nvapi_handle = nvapi
            .find_matching_gpu(bus)?
            .context("NvAPI has no GPU matching the NVML bus")?;
        let receipt_dir = std::env::var("LACT_BLACKWELL_TEST_RECEIPT_DIR")
            .context("LACT_BLACKWELL_TEST_RECEIPT_DIR is required for live SET tests")?;
        let receipt_dir = PathBuf::from(receipt_dir);
        ensure!(receipt_dir.is_dir(), "receipt directory does not exist");

        let original_control = get_domain_control(&driver)?;
        std::fs::write(
            receipt_dir.join("msvdd-domain-control-original.bin"),
            &original_control,
        )?;
        let requested_offsets = match std::env::var("LACT_BLACKWELL_MSVDD_TEST_OFFSET_UV") {
            Ok(value) => {
                let requested = value.parse::<i32>()?;
                ensure!(
                    [VALIDATED_MSVDD_OFFSET_MIN_UV, VALIDATED_MSVDD_OFFSET_MAX_UV]
                        .contains(&requested),
                    "live MSVDD test offset must be one of the experimental-envelope endpoints"
                );
                vec![requested]
            }
            Err(_) => vec![VALIDATED_MSVDD_OFFSET_MIN_UV, VALIDATED_MSVDD_OFFSET_MAX_UV],
        };
        for requested in requested_offsets {
            live_composite_msvdd_transaction(
                &driver,
                &nvapi,
                nvapi_handle,
                contract.clone(),
                requested,
                &receipt_dir,
            )?;
        }
        let final_control = get_domain_control(&driver)?;
        std::fs::write(
            receipt_dir.join("msvdd-domain-control-final.bin"),
            &final_control,
        )?;
        ensure_control_equal(&original_control, &final_control)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires explicit LACT_ALLOW_BLACKWELL_VF_POINT_SET_TEST=1 and performs restored private V/F point SETs"]
    fn live_xbar_sys_vf_point_transactions() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_VF_POINT_SET_TEST").as_deref() != Ok("1") {
            eprintln!(
                "skipped: set LACT_ALLOW_BLACKWELL_VF_POINT_SET_TEST=1 to authorize private V/F point SETs"
            );
            return Ok(());
        }

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let pci = device.pci_info()?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &pci.bus_id,
        );
        ensure!(
            contract.state == NvidiaPrivateApiState::Verified,
            "live point write contract is not verified: {:?}: {}",
            contract.state,
            contract.reason.as_deref().unwrap_or("no reason")
        );
        let receipt_dir = PathBuf::from(
            std::env::var("LACT_BLACKWELL_TEST_RECEIPT_DIR")
                .context("LACT_BLACKWELL_TEST_RECEIPT_DIR is required for live SET tests")?,
        );
        ensure!(receipt_dir.is_dir(), "receipt directory does not exist");

        let original_runtime = read(&driver, contract.clone())?;
        let original_vf_control = get_vf_control(&driver, &original_runtime)?;
        let original_domain_control = get_domain_control(&driver)?;
        std::fs::write(
            receipt_dir.join("vf-control-original.bin"),
            &original_vf_control,
        )?;
        std::fs::write(
            receipt_dir.join("vf-domain-control-original.bin"),
            &original_domain_control,
        )?;

        let point_index = std::env::var("LACT_BLACKWELL_VF_POINT_INDEX")
            .ok()
            .map(|value| value.parse::<u16>())
            .transpose()?
            .unwrap_or(96);
        let requested_offsets = match std::env::var("LACT_BLACKWELL_VF_POINT_PROBE_KHZ") {
            Ok(values) => values
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::parse::<i32>)
                .collect::<Result<Vec<_>, _>>()?,
            Err(_) => vec![
                VALIDATED_POINT_OFFSET_MIN_KHZ,
                VALIDATED_POINT_OFFSET_MAX_KHZ,
            ],
        };
        ensure!(!requested_offsets.is_empty(), "point probe list is empty");
        let probe_min = VALIDATED_POINT_OFFSET_MIN_KHZ;
        let probe_max = VALIDATED_POINT_OFFSET_MAX_KHZ;
        ensure!(
            requested_offsets
                .iter()
                .all(|requested| (probe_min..=probe_max).contains(requested)),
            "point probe request is outside {probe_min}..{probe_max} kHz"
        );

        for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
            for &requested in &requested_offsets {
                live_vf_point_transaction(
                    &driver,
                    contract.clone(),
                    domain,
                    point_index,
                    requested,
                    &receipt_dir,
                )?;
            }
        }

        let final_runtime = read(&driver, contract)?;
        let final_vf_control = get_vf_control(&driver, &final_runtime)?;
        let final_domain_control = get_domain_control(&driver)?;
        std::fs::write(receipt_dir.join("vf-control-final.bin"), &final_vf_control)?;
        std::fs::write(
            receipt_dir.join("vf-domain-control-final.bin"),
            &final_domain_control,
        )?;
        ensure_vf_control_equal(&original_vf_control, &final_vf_control)?;
        ensure_control_equal(&original_domain_control, &final_domain_control)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires explicit LACT_ALLOW_BLACKWELL_PROP_RATIO_SET_TEST=1 and performs a restored propagation SET"]
    fn live_gpc_to_xbar_propagation_transaction() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_PROP_RATIO_SET_TEST").as_deref() != Ok("1") {
            eprintln!(
                "skipped: set LACT_ALLOW_BLACKWELL_PROP_RATIO_SET_TEST=1 to authorize propagation SET"
            );
            return Ok(());
        }
        let requested = u32::from_str_radix(
            std::env::var("LACT_BLACKWELL_PROP_RATIO_RAW")
                .context("LACT_BLACKWELL_PROP_RATIO_RAW is required")?
                .trim_start_matches("0x"),
            16,
        )?;
        ensure!(
            [
                VALIDATED_PROP_RATIO_MIN_U16_16,
                VALIDATED_PROP_RATIO_MAX_U16_16
            ]
            .contains(&requested),
            "live ratio test must use an experimental-envelope endpoint"
        );

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let pci = device.pci_info()?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &pci.bus_id,
        );
        ensure!(
            contract.state == NvidiaPrivateApiState::Verified,
            "live propagation contract is not verified: {:?}: {}",
            contract.state,
            contract.reason.as_deref().unwrap_or("no reason")
        );
        let receipt_dir = PathBuf::from(
            std::env::var("LACT_BLACKWELL_TEST_RECEIPT_DIR")
                .context("LACT_BLACKWELL_TEST_RECEIPT_DIR is required")?,
        );
        ensure!(receipt_dir.is_dir(), "receipt directory does not exist");

        let baseline = read(&driver, contract.clone())?;
        let baseline_ratio = baseline
            .gpc_to_xbar_propagation
            .as_ref()
            .context("baseline has no propagation")?
            .ratio_u16_16;
        ensure!(
            baseline_ratio != requested,
            "requested ratio already active"
        );
        let original_propagation = get_propagation_control(&driver)?;
        let original_domain = get_domain_control(&driver)?;
        let original_vf = get_vf_control(&driver, &baseline)?;
        let baseline_xbar_average = sample_clock_average(&driver, NvidiaClockDomain::Xbar)?;
        let mut config = BlackwellControlConfiguration {
            contract_binding: BlackwellContractBinding::from_runtime(&baseline.contract)
                .context("could not bind verified runtime")?,
            gpc_to_xbar_ratio_u16_16: Some(requested),
            ..Default::default()
        };
        // No other control is part of this single-variable request.
        config.domains.clear();

        let restore_point = match apply_domain_control(&driver, contract.clone(), &config)? {
            DomainControlApply::Applied(restore_point) => restore_point,
            DomainControlApply::Unchanged => return Err(anyhow!("ratio transaction unchanged")),
            DomainControlApply::Skipped(reason) => {
                return Err(anyhow!("ratio transaction skipped: {reason}"));
            }
        };
        let applied_propagation = get_propagation_control(&driver)?;
        let verification = (|| -> anyhow::Result<NvidiaMultiDomainVfInfo> {
            let applied = read(&driver, contract.clone())?;
            ensure!(
                applied
                    .gpc_to_xbar_propagation
                    .as_ref()
                    .context("applied propagation disappeared")?
                    .ratio_u16_16
                    == requested,
                "propagation STATUS did not adopt 0x{requested:08x}"
            );
            ensure_control_equal(&original_domain, &get_domain_control(&driver)?)?;
            ensure_vf_control_equal(&original_vf, &get_vf_control(&driver, &applied)?)?;
            let applied_xbar_average = sample_clock_average(&driver, NvidiaClockDomain::Xbar)?;
            eprintln!(
                "propagation ratio 0x{baseline_ratio:08x}->0x{requested:08x}; measured XBAR single {:?}->{:?} kHz, 25-sample average {baseline_xbar_average}->{applied_xbar_average} kHz",
                measured_msvdd_clocks(&baseline)[0],
                measured_msvdd_clocks(&applied)[0]
            );
            Ok(applied)
        })();

        let restoration = restore_domain_control(&driver, contract.clone(), &restore_point)
            .and_then(|()| read(&driver, contract));
        let restored = restoration.context("propagation restore failed")?;
        ensure!(
            restored
                .gpc_to_xbar_propagation
                .as_ref()
                .context("restored propagation disappeared")?
                .ratio_u16_16
                == baseline_ratio,
            "restored ratio differs from baseline"
        );
        let restored_propagation = get_propagation_control(&driver)?;
        ensure_propagation_control_equal(&original_propagation, &restored_propagation)?;
        ensure_control_equal(&original_domain, &get_domain_control(&driver)?)?;
        ensure_vf_control_equal(&original_vf, &get_vf_control(&driver, &restored)?)?;
        let applied = verification?;
        let name = format!("propagation-{requested:08x}");
        std::fs::write(
            receipt_dir.join(format!("{name}-original.bin")),
            original_propagation,
        )?;
        std::fs::write(
            receipt_dir.join(format!("{name}-applied.bin")),
            applied_propagation,
        )?;
        std::fs::write(
            receipt_dir.join(format!("{name}-restored.bin")),
            restored_propagation,
        )?;
        std::fs::write(
            receipt_dir.join(format!("{name}-readback.txt")),
            format!("baseline={baseline:#?}\napplied={applied:#?}\nrestored={restored:#?}\n"),
        )?;
        Ok(())
    }

    fn sample_clock_average(
        driver: &DriverHandle,
        domain: NvidiaClockDomain,
    ) -> anyhow::Result<u32> {
        let mut sum = 0_u64;
        for _ in 0..25 {
            sum += u64::from(measure_clock(driver, domain)?);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        (sum / 25).try_into().context("clock average exceeds u32")
    }

    #[allow(clippy::too_many_arguments)]
    fn live_vf_point_transaction(
        driver: &DriverHandle,
        contract: NvidiaPrivateApiContract,
        domain: NvidiaClockDomain,
        point_index: u16,
        requested: i32,
        receipt_dir: &Path,
    ) -> anyhow::Result<()> {
        let baseline = read(driver, contract.clone())?;
        let baseline_domain = baseline
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("baseline has no {domain:?} domain"))?;
        let baseline_point = baseline_domain
            .points
            .get(usize::from(point_index))
            .with_context(|| format!("baseline {domain:?} has no point {point_index}"))?;
        let current = baseline_point.control_freq_offset_khz;
        ensure!(
            current != requested,
            "{domain:?} point {point_index} already equals requested endpoint"
        );
        let baseline_domain_control = get_domain_control(driver)?;
        let baseline_vf_control = get_vf_control(driver, &baseline)?;
        let mut config = BlackwellControlConfiguration {
            contract_binding: BlackwellContractBinding::from_runtime(&baseline.contract)
                .context("could not bind verified runtime")?,
            ..Default::default()
        };
        config
            .domains
            .entry(domain)
            .or_default()
            .point_offsets_khz
            .insert(point_index, requested);

        let restore_point = match apply_domain_control(driver, contract.clone(), &config)? {
            DomainControlApply::Applied(restore_point) => restore_point,
            DomainControlApply::Unchanged => {
                return Err(anyhow!(
                    "{domain:?} point {point_index} transaction unexpectedly had no change"
                ));
            }
            DomainControlApply::Skipped(reason) => {
                return Err(anyhow!(
                    "{domain:?} point {point_index} transaction was skipped: {reason}"
                ));
            }
        };
        let receipt_name = format!("{domain:?}-point-{point_index}-{requested:+}").to_lowercase();
        let applied_control = get_vf_control(driver, &read(driver, contract.clone())?)?;
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-applied-control.bin")),
            &applied_control,
        )?;

        let verification = (|| -> anyhow::Result<NvidiaMultiDomainVfInfo> {
            let applied = read(driver, contract.clone())?;
            let applied_domain = applied
                .domains
                .iter()
                .find(|candidate| candidate.domain == domain)
                .context("applied readback lost target domain")?;
            let applied_point = &applied_domain.points[usize::from(point_index)];
            std::fs::write(
                receipt_dir.join(format!("{receipt_name}-applied-readback.txt")),
                format!("baseline={baseline:#?}\napplied={applied:#?}\n"),
            )?;
            eprintln!(
                "{domain:?} point {point_index}: requested control {current}->{requested} kHz; readback control {}->{} kHz; effective {}->{} kHz; total {}->{} kHz",
                baseline_point.control_freq_offset_khz,
                applied_point.control_freq_offset_khz,
                baseline_point.effective_freq_khz,
                applied_point.effective_freq_khz,
                baseline_point.total_freq_offset_khz,
                applied_point.total_freq_offset_khz,
            );
            ensure_point_only_shift(
                baseline_domain,
                applied_domain,
                point_index,
                requested - current,
            )?;
            for before in baseline
                .domains
                .iter()
                .filter(|candidate| candidate.domain != domain)
            {
                let after = applied
                    .domains
                    .iter()
                    .find(|candidate| candidate.domain == before.domain)
                    .context("applied readback lost a non-target domain")?;
                ensure!(
                    before.clock_offset_khz == after.clock_offset_khz
                        && before.voltage_offset_uv == after.voltage_offset_uv
                        && before.points == after.points,
                    "non-target {:?} changed during {domain:?} point transaction",
                    before.domain
                );
            }
            ensure_control_equal(&baseline_domain_control, &get_domain_control(driver)?)?;
            eprintln!(
                "{domain:?} point {point_index}: control {current}->{requested} kHz; effective {}->{} kHz; measured {:?}->{:?} kHz",
                baseline_point.effective_freq_khz,
                applied_domain.points[usize::from(point_index)].effective_freq_khz,
                baseline_domain.measured_clock_khz,
                applied_domain.measured_clock_khz,
            );
            Ok(applied)
        })();

        let restoration = restore_domain_control(driver, contract.clone(), &restore_point)
            .and_then(|()| {
                let restored = read(driver, contract)?;
                for before in &baseline.domains {
                    let after = restored
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == before.domain)
                        .context("restored readback lost a domain")?;
                    ensure_restored_domain_controls_equal(before, after)?;
                }
                ensure_control_equal(&baseline_domain_control, &get_domain_control(driver)?)?;
                Ok(restored)
            });
        let restored = restoration.context("live V/F point restore did not verify")?;
        let restored_control = get_vf_control(driver, &restored)?;
        ensure_vf_control_equal(&baseline_vf_control, &restored_control)?;
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-restored-control.bin")),
            &restored_control,
        )?;
        let applied = verification?;
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-readback.txt")),
            format!("baseline={baseline:#?}\napplied={applied:#?}\nrestored={restored:#?}\n"),
        )?;
        Ok(())
    }

    fn ensure_point_only_shift(
        before: &NvidiaVfDomain,
        after: &NvidiaVfDomain,
        point_index: u16,
        delta_khz: i32,
    ) -> anyhow::Result<()> {
        let domain = before.domain;
        ensure!(
            before.domain == after.domain
                && before.clock_offset_khz == after.clock_offset_khz
                && before.voltage_offset_uv == after.voltage_offset_uv
                && before.points.len() == after.points.len(),
            "target domain-level control changed during point transaction"
        );
        let mut previous_effective_khz = 0_u32;
        for (before_point, after_point) in before.points.iter().zip(&after.points) {
            ensure!(
                before_point.index == after_point.index
                    && before_point.flat_index == after_point.flat_index
                    && before_point.effective_voltage_uv == after_point.effective_voltage_uv
                    && before_point.source_voltage_uv == after_point.source_voltage_uv
                    && before_point.total_voltage_offset_uv == after_point.total_voltage_offset_uv,
                "{domain:?} point {} non-control state changed: flat {}->{}, effective voltage {}->{}, source voltage {}->{}, total voltage {}->{}",
                before_point.index,
                before_point.flat_index,
                after_point.flat_index,
                before_point.effective_voltage_uv,
                after_point.effective_voltage_uv,
                before_point.source_voltage_uv,
                after_point.source_voltage_uv,
                before_point.total_voltage_offset_uv,
                after_point.total_voltage_offset_uv,
            );
            if before_point.index == point_index {
                ensure!(
                    after_point.control_freq_offset_khz
                        == before_point.control_freq_offset_khz + delta_khz,
                    "target point control did not move by {delta_khz} kHz: control {}->{}, effective {}->{}, total {}->{}",
                    before_point.control_freq_offset_khz,
                    after_point.control_freq_offset_khz,
                    before_point.effective_freq_khz,
                    after_point.effective_freq_khz,
                    before_point.total_freq_offset_khz,
                    after_point.total_freq_offset_khz,
                );
            } else {
                ensure!(
                    before_point.control_freq_offset_khz == after_point.control_freq_offset_khz,
                    "non-target {domain:?} point {} control changed",
                    before_point.index,
                );
            }
            ensure!(
                previous_effective_khz <= after_point.effective_freq_khz,
                "{domain:?} effective curve became non-monotonic at point {}: {previous_effective_khz}>{}",
                after_point.index,
                after_point.effective_freq_khz,
            );
            previous_effective_khz = after_point.effective_freq_khz;
        }
        let before_target = &before.points[usize::from(point_index)];
        let after_target = &after.points[usize::from(point_index)];
        ensure!(
            (delta_khz < 0 && after_target.effective_freq_khz <= before_target.effective_freq_khz)
                || (delta_khz > 0
                    && after_target.effective_freq_khz >= before_target.effective_freq_khz)
                || delta_khz == 0,
            "target effective frequency moved opposite the requested direction: delta {delta_khz}, {}->{}",
            before_target.effective_freq_khz,
            after_target.effective_freq_khz,
        );
        Ok(())
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    #[ignore = "requires explicit LACT_ALLOW_BLACKWELL_COMBINED_SET_TEST=1 and performs a restored combined private SET"]
    fn live_combined_frequency_and_msvdd_transaction() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_COMBINED_SET_TEST").as_deref() != Ok("1") {
            eprintln!(
                "skipped: set LACT_ALLOW_BLACKWELL_COMBINED_SET_TEST=1 to authorize the combined private SET"
            );
            return Ok(());
        }

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let pci = device.pci_info()?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &pci.bus_id,
        );
        ensure!(
            contract.state == NvidiaPrivateApiState::Verified,
            "live combined write contract is not verified: {:?}: {}",
            contract.state,
            contract.reason.as_deref().unwrap_or("no reason")
        );
        let bus = pci
            .bus_id
            .split(':')
            .nth(1)
            .context("NVML PCI bus ID has no bus component")?;
        let bus = u32::from_str_radix(bus, 16)?;
        let nvapi = NvApi::new()?;
        let nvapi_handle = nvapi
            .find_matching_gpu(bus)?
            .context("NvAPI has no GPU matching the NVML bus")?;
        let receipt_dir = PathBuf::from(
            std::env::var("LACT_BLACKWELL_TEST_RECEIPT_DIR")
                .context("LACT_BLACKWELL_TEST_RECEIPT_DIR is required for live SET tests")?,
        );
        ensure!(receipt_dir.is_dir(), "receipt directory does not exist");

        let baseline = read(&driver, contract.clone())?;
        let baseline_rails =
            unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
        let original_control = get_domain_control(&driver)?;
        let original_vf_control = get_vf_control(&driver, &baseline)?;
        std::fs::write(
            receipt_dir.join("combined-domain-control-original.bin"),
            &original_control,
        )?;
        std::fs::write(
            receipt_dir.join("combined-vf-control-original.bin"),
            &original_vf_control,
        )?;

        let sample_ms = std::env::var("LACT_BLACKWELL_COMBINED_SAMPLE_MS")
            .ok()
            .map(|value| value.parse::<u64>())
            .transpose()
            .context("invalid LACT_BLACKWELL_COMBINED_SAMPLE_MS")?
            .unwrap_or_default();
        let mut telemetry =
            String::from("phase,elapsed_ms,gpc_khz,xbar_khz,sys_khz,nvd_khz,msvdd_target_uv\n");
        if sample_ms != 0 {
            sample_combined_live_phase(
                &driver,
                &nvapi,
                nvapi_handle,
                "A1",
                sample_ms,
                &mut telemetry,
            )?;
        }

        let mut config = BlackwellControlConfiguration {
            contract_binding: BlackwellContractBinding::from_runtime(&baseline.contract)
                .context("could not bind verified runtime")?,
            ..Default::default()
        };
        let mut frequency_requests = Vec::new();
        for domain in [NvidiaClockDomain::Xbar, NvidiaClockDomain::Sys] {
            let delta_name = match domain {
                NvidiaClockDomain::Xbar => "LACT_BLACKWELL_COMBINED_XBAR_DELTA_KHZ",
                NvidiaClockDomain::Sys => "LACT_BLACKWELL_COMBINED_SYS_DELTA_KHZ",
                NvidiaClockDomain::Gpc | NvidiaClockDomain::Nvd => unreachable!(),
            };
            let delta = std::env::var(delta_name)
                .ok()
                .map(|value| value.parse::<i32>())
                .transpose()
                .with_context(|| format!("invalid {delta_name}"))?
                .unwrap_or(15_000);
            let snapshot = baseline
                .domains
                .iter()
                .find(|candidate| candidate.domain == domain)
                .with_context(|| format!("baseline has no {domain:?} domain"))?;
            let current = snapshot
                .clock_offset_khz
                .with_context(|| format!("baseline {domain:?} offset is absent"))?;
            let min = snapshot
                .clock_offset_min_khz
                .with_context(|| format!("baseline {domain:?} minimum is absent"))?;
            let max = snapshot
                .clock_offset_max_khz
                .with_context(|| format!("baseline {domain:?} maximum is absent"))?;
            let requested = current
                .checked_add(delta)
                .with_context(|| format!("{domain:?} test request overflow"))?;
            ensure!(
                (min..=max).contains(&requested),
                "requested {domain:?} test offset {requested} kHz is outside fresh range {min}..{max} kHz"
            );
            config
                .domains
                .entry(domain)
                .or_default()
                .frequency_offset_khz = Some(requested);
            frequency_requests.push((domain, current, requested));
        }
        let requested_msvdd_uv = std::env::var("LACT_BLACKWELL_COMBINED_MSVDD_OFFSET_UV")
            .ok()
            .map(|value| value.parse::<i32>())
            .transpose()
            .context("invalid LACT_BLACKWELL_COMBINED_MSVDD_OFFSET_UV")?
            .unwrap_or(VALIDATED_MSVDD_OFFSET_MAX_UV);
        config.set_composite_msvdd_offset(requested_msvdd_uv);
        let include_points =
            std::env::var("LACT_BLACKWELL_COMBINED_INCLUDE_POINTS").as_deref() == Ok("1");
        if include_points {
            config
                .domains
                .entry(NvidiaClockDomain::Xbar)
                .or_default()
                .point_offsets_khz
                .insert(0, VALIDATED_POINT_OFFSET_MAX_KHZ);
            config
                .domains
                .entry(NvidiaClockDomain::Sys)
                .or_default()
                .point_offsets_khz
                .insert(0, VALIDATED_POINT_OFFSET_MIN_KHZ);
        }

        let restore_point = match apply_domain_control(&driver, contract.clone(), &config)? {
            DomainControlApply::Applied(restore_point) => restore_point,
            DomainControlApply::Unchanged => {
                return Err(anyhow!(
                    "combined test transaction unexpectedly had no change"
                ));
            }
            DomainControlApply::Skipped(reason) => {
                return Err(anyhow!("combined test transaction was skipped: {reason}"));
            }
        };
        std::fs::write(
            receipt_dir.join("combined-applied-control.bin"),
            get_domain_control(&driver)?,
        )?;
        std::fs::write(
            receipt_dir.join("combined-applied-vf-control.bin"),
            get_vf_control(&driver, &read(&driver, contract.clone())?)?,
        )?;

        let verification =
            (|| -> anyhow::Result<(NvidiaMultiDomainVfInfo, Vec<NvidiaVoltageRailStatus>)> {
                let applied = read(&driver, contract.clone())?;
                let applied_rails =
                    unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
                for domain in [
                    NvidiaClockDomain::Xbar,
                    NvidiaClockDomain::Sys,
                    NvidiaClockDomain::Nvd,
                ] {
                    let before = baseline
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == domain)
                        .with_context(|| format!("baseline has no {domain:?} domain"))?;
                    let after = applied
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == domain)
                        .with_context(|| format!("applied readback has no {domain:?} domain"))?;
                    let requested_frequency = frequency_requests
                        .iter()
                        .find(|(candidate, _, _)| *candidate == domain)
                        .map_or(before.clock_offset_khz, |(_, _, requested)| {
                            Some(*requested)
                        });
                    ensure!(
                        after.clock_offset_khz == requested_frequency,
                        "{domain:?} frequency control did not adopt the combined request"
                    );
                    ensure!(
                        after.voltage_offset_uv == Some(requested_msvdd_uv),
                        "{domain:?} voltage control did not adopt the combined request"
                    );
                    let frequency_delta =
                        after.clock_offset_khz.context("missing applied offset")?
                            - before.clock_offset_khz.context("missing baseline offset")?;
                    let voltage_delta =
                        after.voltage_offset_uv.context("missing applied voltage")?
                            - before
                                .voltage_offset_uv
                                .context("missing baseline voltage")?;
                    let point_delta = include_points.then_some(match domain {
                        NvidiaClockDomain::Xbar => (0, VALIDATED_POINT_OFFSET_MAX_KHZ),
                        NvidiaClockDomain::Sys => (0, VALIDATED_POINT_OFFSET_MIN_KHZ),
                        NvidiaClockDomain::Nvd | NvidiaClockDomain::Gpc => (0, 0),
                    });
                    ensure_combined_domain_shift(
                        before,
                        after,
                        frequency_delta,
                        voltage_delta,
                        point_delta.filter(|(_, delta)| *delta != 0),
                    )?;
                }
                let baseline_gpc = baseline
                    .domains
                    .iter()
                    .find(|domain| domain.domain == NvidiaClockDomain::Gpc)
                    .context("baseline has no GPC domain")?;
                let applied_gpc = applied
                    .domains
                    .iter()
                    .find(|domain| domain.domain == NvidiaClockDomain::Gpc)
                    .context("applied readback has no GPC domain")?;
                ensure!(
                    baseline_gpc.clock_offset_khz == applied_gpc.clock_offset_khz
                        && baseline_gpc.voltage_offset_uv == applied_gpc.voltage_offset_uv
                        && baseline_gpc.points == applied_gpc.points,
                    "GPC/NVVDD curve changed during combined transaction"
                );
                eprintln!(
                    "combined: frequency requests {frequency_requests:?}, points={include_points}, MSVDD {requested_msvdd_uv:+} uV; target {}->{} uV; measured XBAR/SYS/NVD {:?}->{:?}",
                    msvdd_target(&baseline_rails)?,
                    msvdd_target(&applied_rails)?,
                    measured_msvdd_clocks(&baseline),
                    measured_msvdd_clocks(&applied),
                );
                if sample_ms != 0 {
                    sample_combined_live_phase(
                        &driver,
                        &nvapi,
                        nvapi_handle,
                        "B",
                        sample_ms,
                        &mut telemetry,
                    )?;
                }
                Ok((applied, applied_rails))
            })();

        let restoration = restore_domain_control(&driver, contract.clone(), &restore_point)
            .and_then(|()| {
                let restored = read(&driver, contract)?;
                for before in &baseline.domains {
                    let after = restored
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == before.domain)
                        .context("restored readback lost a domain")?;
                    ensure_restored_domain_controls_equal(before, after)?;
                }
                let restored_rails =
                    unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
                Ok((restored, restored_rails))
            });
        let (restored, restored_rails) =
            restoration.context("live combined transaction restore did not verify")?;
        if sample_ms != 0 {
            sample_combined_live_phase(
                &driver,
                &nvapi,
                nvapi_handle,
                "A2",
                sample_ms,
                &mut telemetry,
            )?;
            std::fs::write(receipt_dir.join("combined-telemetry.csv"), &telemetry)?;
        }
        let final_control = get_domain_control(&driver)?;
        std::fs::write(
            receipt_dir.join("combined-restored-control.bin"),
            &final_control,
        )?;
        std::fs::write(
            receipt_dir.join("combined-domain-control-final.bin"),
            &final_control,
        )?;
        ensure_control_equal(&original_control, &final_control)?;
        let final_vf_control = get_vf_control(&driver, &restored)?;
        std::fs::write(
            receipt_dir.join("combined-vf-control-final.bin"),
            &final_vf_control,
        )?;
        ensure_vf_control_equal(&original_vf_control, &final_vf_control)?;
        let (applied, applied_rails) = verification?;
        std::fs::write(
            receipt_dir.join("combined-readback.txt"),
            format!(
                "frequency_requests={frequency_requests:?}\nbaseline_domains={:#?}\napplied_domains={:#?}\nrestored_domains={:#?}\nbaseline_rails={baseline_rails:#?}\napplied_rails={applied_rails:#?}\nrestored_rails={restored_rails:#?}\n",
                baseline.domains, applied.domains, restored.domains,
            ),
        )?;
        Ok(())
    }

    fn sample_combined_live_phase(
        driver: &DriverHandle,
        nvapi: &NvApi,
        nvapi_handle: NvPhysicalGpuHandle,
        phase: &str,
        duration_ms: u64,
        output: &mut String,
    ) -> anyhow::Result<()> {
        let start = std::time::Instant::now();
        loop {
            let elapsed_ms = start.elapsed().as_millis();
            let rails =
                unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
            writeln!(
                output,
                "{phase},{elapsed_ms},{},{},{},{},{}",
                measure_clock(driver, NvidiaClockDomain::Gpc)?,
                measure_clock(driver, NvidiaClockDomain::Xbar)?,
                measure_clock(driver, NvidiaClockDomain::Sys)?,
                measure_clock(driver, NvidiaClockDomain::Nvd)?,
                msvdd_target(&rails)?,
            )?;
            if elapsed_ms >= u128::from(duration_ms) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    }

    fn live_composite_msvdd_transaction(
        driver: &DriverHandle,
        nvapi: &NvApi,
        nvapi_handle: NvPhysicalGpuHandle,
        contract: NvidiaPrivateApiContract,
        requested: i32,
        receipt_dir: &Path,
    ) -> anyhow::Result<()> {
        let baseline = read(driver, contract.clone())?;
        let baseline_rails =
            unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
        let mut config = BlackwellControlConfiguration {
            contract_binding: BlackwellContractBinding::from_runtime(&baseline.contract)
                .context("could not bind verified runtime")?,
            ..Default::default()
        };
        config.set_composite_msvdd_offset(requested);

        let restore_point = match apply_domain_control(driver, contract.clone(), &config)? {
            DomainControlApply::Applied(restore_point) => restore_point,
            DomainControlApply::Unchanged => {
                return Err(anyhow!(
                    "composite MSVDD {requested} uV transaction unexpectedly had no change"
                ));
            }
            DomainControlApply::Skipped(reason) => {
                return Err(anyhow!(
                    "composite MSVDD {requested} uV transaction was skipped: {reason}"
                ));
            }
        };
        let receipt_name = format!("msvdd-{requested:+}");
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-applied-control.bin")),
            get_domain_control(driver)?,
        )?;

        let verification =
            (|| -> anyhow::Result<(NvidiaMultiDomainVfInfo, Vec<NvidiaVoltageRailStatus>)> {
                let applied = read(driver, contract.clone())?;
                let applied_rails =
                    unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
                for domain in [
                    NvidiaClockDomain::Xbar,
                    NvidiaClockDomain::Sys,
                    NvidiaClockDomain::Nvd,
                ] {
                    let before = baseline
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == domain)
                        .with_context(|| format!("baseline has no {domain:?} domain"))?;
                    let after = applied
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == domain)
                        .with_context(|| format!("applied readback has no {domain:?} domain"))?;
                    ensure!(
                        after.voltage_offset_uv == Some(requested),
                        "{domain:?} MSVDD control did not adopt {requested} uV"
                    );
                    let delta = requested
                        - before.voltage_offset_uv.with_context(|| {
                            format!("baseline {domain:?} voltage offset is absent")
                        })?;
                    ensure_voltage_only_domain_shift(before, after, delta)?;
                }

                let baseline_gpc = baseline
                    .domains
                    .iter()
                    .find(|domain| domain.domain == NvidiaClockDomain::Gpc)
                    .context("baseline has no GPC domain")?;
                let applied_gpc = applied
                    .domains
                    .iter()
                    .find(|domain| domain.domain == NvidiaClockDomain::Gpc)
                    .context("applied readback has no GPC domain")?;
                ensure!(
                    baseline_gpc.clock_offset_khz == applied_gpc.clock_offset_khz
                        && baseline_gpc.voltage_offset_uv == applied_gpc.voltage_offset_uv
                        && baseline_gpc.points == applied_gpc.points,
                    "GPC/NVVDD curve changed during composite MSVDD transaction"
                );
                eprintln!(
                    "composite MSVDD {requested:+} uV: target {}->{} uV; measured XBAR/SYS/NVD {:?}->{:?}",
                    msvdd_target(&baseline_rails)?,
                    msvdd_target(&applied_rails)?,
                    measured_msvdd_clocks(&baseline),
                    measured_msvdd_clocks(&applied),
                );
                Ok((applied, applied_rails))
            })();

        let restoration = restore_domain_control(driver, contract.clone(), &restore_point)
            .and_then(|()| {
                let restored = read(driver, contract)?;
                for before in &baseline.domains {
                    let after = restored
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == before.domain)
                        .context("restored readback lost a domain")?;
                    ensure_restored_domain_controls_equal(before, after)?;
                }
                let restored_rails =
                    unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
                Ok((restored, restored_rails))
            });
        let (restored, restored_rails) =
            restoration.context("live composite MSVDD restore did not verify")?;
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-restored-control.bin")),
            get_domain_control(driver)?,
        )?;
        let (applied, applied_rails) = verification?;
        std::fs::write(
            receipt_dir.join(format!("{receipt_name}-readback.txt")),
            format!(
                "baseline_domains={:#?}\napplied_domains={:#?}\nrestored_domains={:#?}\nbaseline_rails={baseline_rails:#?}\napplied_rails={applied_rails:#?}\nrestored_rails={restored_rails:#?}\n",
                baseline.domains, applied.domains, restored.domains,
            ),
        )?;
        Ok(())
    }

    fn ensure_voltage_only_domain_shift(
        before: &NvidiaVfDomain,
        after: &NvidiaVfDomain,
        delta_uv: i32,
    ) -> anyhow::Result<()> {
        ensure!(
            before.domain == after.domain
                && before.clock_offset_khz == after.clock_offset_khz
                && before.voltage_rail == after.voltage_rail
                && before.points.len() == after.points.len(),
            "non-voltage {:?} domain state changed",
            before.domain
        );
        let domain = before.domain;
        for (before, after) in before.points.iter().zip(&after.points) {
            ensure!(
                before.index == after.index
                    && before.flat_index == after.flat_index
                    && before.source_base_freq_khz == after.source_base_freq_khz
                    && before.effective_freq_khz == after.effective_freq_khz
                    && before.source_voltage_uv == after.source_voltage_uv
                    && before.total_freq_offset_khz == after.total_freq_offset_khz
                    && before.control_freq_offset_khz == after.control_freq_offset_khz,
                "non-voltage {:?} point state changed at point {}",
                domain,
                before.index
            );
            ensure!(
                i64::from(after.effective_voltage_uv)
                    == i64::from(before.effective_voltage_uv) + i64::from(delta_uv),
                "{:?} effective voltage point {} did not move by {delta_uv} uV",
                domain,
                before.index
            );
            ensure!(
                after.total_voltage_offset_uv == before.total_voltage_offset_uv + delta_uv,
                "{:?} total voltage offset point {} did not move by {delta_uv} uV",
                domain,
                before.index
            );
        }
        Ok(())
    }

    fn ensure_combined_domain_shift(
        before: &NvidiaVfDomain,
        after: &NvidiaVfDomain,
        frequency_delta_khz: i32,
        voltage_delta_uv: i32,
        point_delta: Option<(u16, i32)>,
    ) -> anyhow::Result<()> {
        ensure!(
            before.domain == after.domain
                && before.voltage_rail == after.voltage_rail
                && before.points.len() == after.points.len(),
            "combined {:?} domain topology changed",
            before.domain
        );
        let domain = before.domain;
        for (before, after) in before.points.iter().zip(&after.points) {
            let point_frequency_delta = point_delta
                .filter(|(index, _)| *index == before.index)
                .map_or(0, |(_, delta)| delta);
            ensure!(
                before.index == after.index
                    && before.flat_index == after.flat_index
                    && before.source_base_freq_khz == after.source_base_freq_khz
                    && before.source_voltage_uv == after.source_voltage_uv
                    && after.control_freq_offset_khz
                        == before.control_freq_offset_khz + point_frequency_delta,
                "combined {domain:?} source/control point state changed at point {}",
                before.index
            );
            ensure!(
                i64::from(after.effective_freq_khz)
                    == i64::from(before.effective_freq_khz)
                        + i64::from(frequency_delta_khz)
                        + i64::from(point_frequency_delta)
                    && after.total_freq_offset_khz
                        == before.total_freq_offset_khz
                            + frequency_delta_khz
                            + point_frequency_delta,
                "combined {domain:?} frequency point {} did not move by domain {frequency_delta_khz} kHz plus point {point_frequency_delta} kHz",
                before.index
            );
            ensure!(
                i64::from(after.effective_voltage_uv)
                    == i64::from(before.effective_voltage_uv) + i64::from(voltage_delta_uv)
                    && after.total_voltage_offset_uv
                        == before.total_voltage_offset_uv + voltage_delta_uv,
                "combined {domain:?} voltage point {} did not move by {voltage_delta_uv} uV",
                before.index
            );
        }
        Ok(())
    }

    fn measured_msvdd_clocks(info: &NvidiaMultiDomainVfInfo) -> [Option<u32>; 3] {
        [
            NvidiaClockDomain::Xbar,
            NvidiaClockDomain::Sys,
            NvidiaClockDomain::Nvd,
        ]
        .map(|domain| {
            info.domains
                .iter()
                .find(|candidate| candidate.domain == domain)
                .and_then(|domain| domain.measured_clock_khz)
        })
    }

    fn live_domain_frequency_transaction(
        driver: &DriverHandle,
        nvapi: &NvApi,
        nvapi_handle: NvPhysicalGpuHandle,
        contract: NvidiaPrivateApiContract,
        domain: NvidiaClockDomain,
        receipt_dir: &Path,
    ) -> anyhow::Result<()> {
        let baseline = read(driver, contract.clone())?;
        let baseline_rails =
            unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
        let baseline_domain = baseline
            .domains
            .iter()
            .find(|candidate| candidate.domain == domain)
            .with_context(|| format!("baseline has no {domain:?} domain"))?;
        let current = baseline_domain.clock_offset_khz.context("missing offset")?;
        let min = baseline_domain
            .clock_offset_min_khz
            .context("missing minimum")?;
        let max = baseline_domain
            .clock_offset_max_khz
            .context("missing maximum")?;
        let requested = if current + 15_000 <= max {
            current + 15_000
        } else {
            ensure!(current - 15_000 >= min, "no safe 15 MHz test direction");
            current - 15_000
        };
        let mut config = BlackwellControlConfiguration {
            contract_binding: BlackwellContractBinding::from_runtime(&baseline.contract)
                .context("could not bind verified runtime")?,
            ..Default::default()
        };
        config
            .domains
            .entry(domain)
            .or_default()
            .frequency_offset_khz = Some(requested);

        let restore_point = match apply_domain_control(driver, contract.clone(), &config)? {
            DomainControlApply::Applied(restore_point) => restore_point,
            DomainControlApply::Unchanged => {
                return Err(anyhow!(
                    "{domain:?} test transaction unexpectedly had no change"
                ));
            }
            DomainControlApply::Skipped(reason) => {
                return Err(anyhow!("{domain:?} test transaction was skipped: {reason}"));
            }
        };
        let domain_file = format!("{domain:?}").to_lowercase();
        std::fs::write(
            receipt_dir.join(format!("{domain_file}-applied-control.bin")),
            get_domain_control(driver)?,
        )?;

        let verification = (|| -> anyhow::Result<Vec<NvidiaVoltageRailStatus>> {
            let applied = read(driver, contract.clone())?;
            let applied_rails =
                unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle)? };
            let applied_domain = applied
                .domains
                .iter()
                .find(|candidate| candidate.domain == domain)
                .context("applied readback lost target domain")?;
            ensure!(
                applied_domain.clock_offset_khz == Some(requested),
                "{domain:?} control readback did not adopt {requested} kHz"
            );
            ensure!(
                applied_domain.voltage_rail == baseline_domain.voltage_rail
                    && applied_domain.voltage_offset_uv == baseline_domain.voltage_offset_uv,
                "{domain:?} rail assignment or voltage offset changed during a frequency-only transaction"
            );
            let delta = requested - current;
            for (before, after) in baseline_domain.points.iter().zip(&applied_domain.points) {
                ensure!(
                    after.index == before.index
                        && after.flat_index == before.flat_index
                        && after.source_base_freq_khz == before.source_base_freq_khz
                        && after.effective_voltage_uv == before.effective_voltage_uv
                        && after.source_voltage_uv == before.source_voltage_uv
                        && after.total_voltage_offset_uv == before.total_voltage_offset_uv
                        && after.control_freq_offset_khz == before.control_freq_offset_khz,
                    "{domain:?} non-frequency point state changed at point {}",
                    before.index
                );
                ensure!(
                    i64::from(after.effective_freq_khz)
                        == i64::from(before.effective_freq_khz) + i64::from(delta),
                    "{domain:?} effective point {} did not move by {delta} kHz",
                    before.index
                );
                ensure!(
                    after.total_freq_offset_khz == before.total_freq_offset_khz + delta,
                    "{domain:?} total offset point {} did not move by {delta} kHz",
                    before.index
                );
            }
            for before in baseline
                .domains
                .iter()
                .filter(|candidate| candidate.domain != domain)
            {
                let after = applied
                    .domains
                    .iter()
                    .find(|candidate| candidate.domain == before.domain)
                    .context("applied readback lost a non-target domain")?;
                ensure!(
                    before.clock_offset_khz == after.clock_offset_khz
                        && before.points == after.points,
                    "non-target {:?} changed during {domain:?} transaction",
                    before.domain
                );
            }
            eprintln!(
                "{domain:?}: control {current}->{requested} kHz, measured {:?}->{:?} kHz, MSVDD target {}->{} uV",
                baseline_domain.measured_clock_khz,
                applied_domain.measured_clock_khz,
                msvdd_target(&baseline_rails)?,
                msvdd_target(&applied_rails)?,
            );
            Ok(applied_rails)
        })();

        let restoration = restore_domain_control(driver, contract.clone(), &restore_point)
            .and_then(|()| {
                let restored = read(driver, contract)?;
                for before in &baseline.domains {
                    let after = restored
                        .domains
                        .iter()
                        .find(|candidate| candidate.domain == before.domain)
                        .context("restored readback lost a domain")?;
                    ensure_restored_domain_controls_equal(before, after)?;
                }
                unsafe { nvapi.blackwell_voltage_rails_get_status_610_57_04(nvapi_handle) }
            });
        let restored_rails = restoration.context("live transaction restore did not verify")?;
        std::fs::write(
            receipt_dir.join(format!("{domain_file}-restored-control.bin")),
            get_domain_control(driver)?,
        )?;
        let applied_rails = verification?;
        std::fs::write(
            receipt_dir.join(format!("{domain_file}-voltage-rails.txt")),
            format!(
                "baseline={baseline_rails:#?}\napplied={applied_rails:#?}\nrestored={restored_rails:#?}\n"
            ),
        )?;
        Ok(())
    }

    fn msvdd_target(rails: &[NvidiaVoltageRailStatus]) -> anyhow::Result<u32> {
        rails
            .iter()
            .find(|rail| rail.rail == 1)
            .map(|rail| rail.current_target_uv)
            .context("voltage STATUS has no MSVDD rail")
    }

    fn ensure_restored_domain_controls_equal(
        before: &NvidiaVfDomain,
        after: &NvidiaVfDomain,
    ) -> anyhow::Result<()> {
        ensure!(
            before.domain == after.domain
                && before.clock_offset_khz == after.clock_offset_khz
                && before.voltage_rail == after.voltage_rail
                && before.voltage_offset_uv == after.voltage_offset_uv,
            "restored {:?} domain control differs from baseline",
            before.domain
        );
        ensure!(
            before.points.len() == after.points.len()
                && before
                    .points
                    .iter()
                    .zip(&after.points)
                    .all(|(before, after)| {
                        before.index == after.index
                            && before.flat_index == after.flat_index
                            && before.control_freq_offset_khz == after.control_freq_offset_khz
                    }),
            "restored {:?} point control differs from baseline",
            before.domain
        );
        Ok(())
    }

    #[test]
    #[ignore = "emergency-only complete preimage restore; requires explicit environment gates"]
    fn live_restore_domain_control_from_receipt() -> anyhow::Result<()> {
        if std::env::var("LACT_ALLOW_BLACKWELL_RESTORE_TEST").as_deref() != Ok("1") {
            eprintln!(
                "skipped: set LACT_ALLOW_BLACKWELL_RESTORE_TEST=1 for emergency preimage restore"
            );
            return Ok(());
        }
        let receipt = std::env::var("LACT_BLACKWELL_RESTORE_RECEIPT")
            .context("LACT_BLACKWELL_RESTORE_RECEIPT is required")?;
        let control = std::fs::read(receipt)?;
        ensure!(
            control.len() == CLK_DOMAINS_CONTROL_SIZE
                && load_u32(&control, PRIMARY_MASK_OFFSET)? == CONTROLLABLE_DOMAIN_MASK,
            "invalid emergency restore receipt"
        );

        let nvml = Nvml::init()?;
        let device = nvml.device_by_index(0)?;
        let driver = DriverHandle::open(device.minor_number()?)?;
        let contract = inspect_contract(
            nvml.sys_driver_version().ok(),
            device.vbios_version().ok(),
            &device.pci_info()?.bus_id,
        );
        let runtime = read(&driver, contract)?;
        ensure!(
            runtime.contract.state == NvidiaPrivateApiState::Verified,
            "refusing emergency restore under an unverified contract"
        );
        set_and_verify_domain_control(&driver, &control)
    }
}
