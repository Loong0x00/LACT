info-page = 硬件信息
oc-page = 超频
thermals-page = 散热
software-page = 软件信息
hardware-info = 硬件信息
system-section = 系统
lact-daemon = LACT 守护进程
lact-gui = LACT 图形用户界面
kernel-version = 内核版本
instance = 实例
compute-units = 计算单元数
device-name = 设备名称
platform-name = 平台名称
api-version = API 版本
version = 版本
driver-name = 驱动名称
driver-version = 驱动版本
cl-c-version = OpenCL C 版本
workgroup-size = 工作组大小
global-memory = 全局内存
local-memory = 本地内存
features = 特性
extensions = 扩展
show-button = 显示
device-not-found = 未找到 { $kind } 设备
cache-info = 缓存信息
cache-data = 数据
monitoring-section = 监控
fan-control-section = 风扇控制
temperatures = 温度
oc-missing-fan-control-warning = 警告：超频支持已禁用，风扇控制功能不可用。
fan-speed = 风扇速度
throttling = 降频
auto-page = 自动
curve-page = 曲线
static-page = 固定
target-temp = 目标温度 (°C)
acoustic-limit = 噪音限制 (转/分钟)
acoustic-target = 噪音目标 (转/分钟)
min-fan-speed = 最小风扇转速 (%)
zero-rpm = 零转速
zero-rpm-stop-temp = 零转速停转温度 (°C)
static-speed = 固定转速 (%)
reset-button = 重置
pmfw-reset-warning = 警告：此操作会重置风扇固件设置！
temperature-sensor = 温度传感器
spindown-delay-tooltip = 风扇降速前，GPU 需要在较低温度下保持的时间
spindown-delay = 降速延迟 (ms)
speed-change-threshold = 转速变化阈值 (°C)
automatic-mode-threshold = 自动模式阈值 (°C)
automatic-mode-threshold-tooltip =
    当温度低于此值时，自动切换风扇控制为自动模式。

    许多英伟达 GPU 仅在自动风扇控制模式下支持风扇停转，而自定义曲线通常只支持有限的转速范围 (例如 30%–100%)。

    此选项通过仅在高于该温度时使用自定义曲线来绕过此限制，而在低于该温度时使用显卡内置且支持零转速的自动模式。
amd-oc = AMD 超频
amd-oc-disabled = 未启用 AMD 超频支持！<a href="https://github.com/ilya-zlobintsev/LACT/wiki/Overclocking-(AMD)">一些功能将不可用。</a>
amd-oc-status =
    AMD 超频当前状态 : <b>{ $status ->
        [true] 已启用
        [false] 已禁用
       *[other] 未知
    }</b>
amd-oc-detected-system-config =
    检测到的系统配置： <b>{ $config ->
        [unsupported] 不支持
       *[other] { $config }
    }</b>
disable-amd-oc = 禁用 AMD 超频
enable-amd-oc = 启用 AMD 超频
edit-graphs = 编辑
apply-button = 应用
cancel = 取消
amd-cache-desc =
    { $size } L{ $level } { $types } 缓存{ $shared ->
        [1] ，每个 CU 独立
       *[other] ，在 { $shared } 个 CU 间共享
    }
nvidia-cache-desc = { $size } L{ $level }
cache-instruction = 指令
cache-cpu = 处理器
amd-oc-description =
    { $config ->
        [rpm-ostree] 此选项通过 <b>rpm-ostree</b> 启动标志来切换 AMD overdrive 支持。
        [unsupported]
            当前系统未被识别为支持自动 overdrive 配置。
            您可以尝试通过 LACT 启用超频，但可能需要手动重新生成 initramfs 才能生效。
            如果仍无法生效，备用方案是在引导程序中添加 <b>amdgpu.ppfeaturemask=0xffffffff</b> 启动参数。
       *[other] 此选项通过在 <b>{ $path }</b> 创建文件并更新 initramfs 来切换 AMD overdrive 支持。
    }

    可通过 <a href="https://github.com/ilya-zlobintsev/LACT/wiki/Overclocking-(AMD)"> Wiki 文档</a> 查阅更多信息。
enable-amd-oc-description = 此操作将通过在 <b>{ $path }</b> 创建文件并更新 initramfs 来启用 amdgpu 驱动的 Overdrive 特性。您确定要继续吗？
disable-amd-oc-description = 此操作将在下一次重启时禁用 AMD 超频 (Overdrive) 支持。
amd-oc-updating-configuration = 正在更新配置 (可能需要一些时间)
amd-oc-updating-done = 配置已更新，请重启以应用更改。
reset-config = 重置配置
reset-config-description = 您确定要重置所有 GPU 配置吗？
revert-button = 还原
power-cap = 功耗限制
watt = W
ghz = GHz
mhz = MHz
stats-section = 状态统计
gpu-clock = GPU 核心时钟
gpu-clock-avg = GPU 核心时钟 (平均)
gpu-clock-target = GPU 核心时钟 (目标)
gpu-voltage = GPU 电压
gpu-temp = 温度
gpu-usage = GPU 使用率
vram-clock = 显存时钟
power-usage = 功耗
no-throttling = 无
missing-stat = N/A
vram-usage = 显存使用：
performance-level-high = 最高时钟
performance-level-low = 最低时钟
performance-level-manual = 手动
performance-level-auto-description = 自动调节 GPU 和显存时钟 (默认)
performance-level-high-description = 始终使用 GPU 和显存的最高时钟速度。
performance-level-low-description = 始终使用 GPU 和显存的最低时钟速度。
performance-level-manual-description = 手动性能控制。
performance-level = 性能等级
power-profile-mode = 功耗模式:
manual-level-needed = 必须将性能等级设置为“手动”，才能使用电源状态和模式
overclock-section = 时钟速度和电压
nvidia-oc-info = 超频信息
oc-warning = 更改这些数值可能导致系统不稳定，并存在损坏硬件的风险！
show-all-pstates = 显示所有 P-State
enable-gpu-locked-clocks = 启用 GPU 时钟锁定
enable-vram-locked-clocks = 启用显存时钟锁定
mebibyte = MiB
unknown-throttling = 未知
performance-level-auto = 自动
name = 名称
save = 保存
default-profile = 默认
pstate-list-description = <b>以下数值为各 P-State 的时钟偏移，从最高性能到最低性能排列。</b>
no-clocks-data = 无可用时钟数据
reset-oc-tooltip = 警告：此操作会重置所有时钟设置为默认值！
gpu-clock-offset = GPU 时钟偏移 (MHz)
max-gpu-clock = 最大 GPU 时钟 (MHz)
max-vram-clock = 最大显存时钟 (MHz)
max-gpu-voltage = 最大 GPU 电压 (mV)
min-gpu-clock = 最小 GPU 时钟 (MHz)
min-vram-clock = 最小显存时钟 (MHz)
min-gpu-voltage = 最小 GPU 电压 (mV)
gpu-voltage-offset = GPU 电压偏移 (mV)
gpu-pstate-clock-offset = GPU P-State { $pstate } 时钟偏移 (MHz)
vram-pstate-clock-offset = 显存 P-State { $pstate } 时钟偏移 (MHz)
gpu-pstate-clock = GPU P-State { $pstate } 时钟 (MHz)
mem-pstate-clock = 显存 P-State { $pstate } 时钟 (MHz)
gpu-pstate-clock-voltage = GPU P-State { $pstate } 电压 (mV)
mem-pstate-clock-voltage = GPU P-State { $pstate } 电压(mV)
pstates = 电源状态
gpu-pstates = GPU 电源状态
vram-pstates = 显存电源状态
pstates-manual-needed = 必须将性能等级设置为“手动”，才能切换电源状态
enable-pstate-config = 启用电源状态配置
show-historical-charts = 显示图表
show-process-monitor = 显示进程监视器
generate-debug-snapshot = 生成调试快照
dump-vbios = 转储 VBIOS
reset-all-config = 重置所有配置
stats-update-interval = 更新间隔 (ms)
historical-data-title = 历史数据
graphs-per-row = 每行图表数量：
time-period-seconds = 时间周期 (秒)：
reset-all-graphs-tooltip = 重置所有图表为默认
add-graph = 添加图表
delete-graph = 删除图表
export-csv = 导出为 CSV
edit-graph-sensors = 编辑图表传感器
reconnecting-to-daemon = 守护进程连接丢失，正在重新连接...
daemon-connection-lost = 连接丢失
plot-show-detailed-info = 显示详细信息
settings-profile = 设置配置文件
auto-switch-profiles = 自动切换
add-profile = 添加新配置文件
import-profile = 从文件导入配置文件
create-profile = 创建配置文件
profile-copy-from = 复制设置自：
create = 创建
rename-profile = 重命名配置文件
rename-profile-from = 将配置文件 <b>{ $old_name }</b> 重命名为：
delete-profile = 删除配置文件
edit-rules = 编辑规则
edit-rule = 编辑规则
remove-rule = 移除规则
profile-rules = 配置文件规则
export-to-file = 导出至文件
move-up = 上移
move-down = 下移
profile-activation = 激活
profile-hooks = 挂钩
profile-activation-desc = 满足以下条件时，激活配置文件 '{ $name }'：
any-rules-matched = 匹配以下任意规则时：
all-rules-matched = 匹配以下所有规则时：
activation-settings-status =
    当前选择的激活设置 <b>{ $matched ->
        [true] 已匹配
       *[false] 未匹配
    }</b>
activation-auto-switching-disabled = 当前已禁用自动配置文件切换
profile-hook-command = 运行以下命令，当配置文件 '{ $cmd }' ：
profile-hook-activated = 已激活：
profile-hook-deactivated = 已停用：
profile-hook-note = 注意：这些命令由 LACT 守护进程以 root 身份执行，无法访问桌面环境。因此，不能直接用于启动图形化应用程序。
profile-rule-process-tab = 进程正在运行时
profile-rule-gamemode-tab = 游戏模式激活时
profile-rule-process-name = 进程名称：
profile-rule-args-contain = 参数中包含：
profile-rule-specific-process = 使用特定进程：
nvidia-oc-description =
    英伟达超频功能包括为GPU和显存设置时钟速度偏移，使用“锁定时钟”特性限制时钟速度范围。

    在许多显卡上，显存时钟速度偏移对实际显存时钟速度的影响仅为偏移数值的一半。
    例如， +1000MHz 的显存偏移可能只会使测得的显存速度增加 500MHz.
    这是正常现象，因为英伟达处理 GDDR 数据速率的方式就是如此。请据此调整你的超频设置。

    可通过将锁定时钟选项与正时钟偏移结合使用，实现类似降压效果。
    这种方式会强制 GPU 在受锁定时钟限制的电压下运行，同时通过偏移实现更高的时钟速度。
    如果偏移过高，可能会导致系统不稳定。
gibibyte = GiB
crash-page-title = 应用程序崩溃
exit = 退出
kibibyte = KiB
displays-page = 显示信息
hw-ip-info = 硬件 IP 信息
confirm-settings = 确认设置
settings-confirmation = 您想保存新设置吗？（在{ $seconds_left }秒后自动复原）
bytes = 字节
vf-curve-editor = 电压/频率曲线编辑器
msvdd-vf-curve-viewer = MSVDD 电压/频率曲线
msvdd-vf-read-only-warning = 此视图每次从驱动私有状态重新读取。在驱动、GSP、库以及实时 VBIOS ROM 的完整契约全部验证前，编辑保持禁用。
msvdd-vf-local-draft-warning = 此窗口编辑绑定完整契约的请求草稿。“应用”会以完整 preimage 事务写入 XBAR/SYS 域与逐点偏移，以及共享物理 MSVDD 上彼此独立的 XBAR/SYS/NVD 映射偏移。传播与小范围 NVD 域频率控制必须显式启用实验模式；NVD 逐点 SET 的正负两向请求都被新鲜回读丢弃，因此保持禁用。
msvdd-vf-constraint-note = 频点手柄和虚线请求表示原始 CONTROL；实线请求只预览已观察到的驱动约束（向右单调压平、相邻上升最多 390 MHz）。“应用”后的新鲜回读才是最终权威。
msvdd-vf-unavailable = 此 GPU 或驱动契约没有可用的多域电压/频率状态。
msvdd-vf-offset-explanation = 淡色线移除了运行时总偏移。该总值可能同时含 VBIOS、出厂和客户端贡献，不能伪装成纯 VBIOS 偏移。
msvdd-vf-visible-curves = 显示曲线：
msvdd-vf-local-request = 本地组合请求预览
msvdd-vf-edit-domain = 当前编辑域：
msvdd-vf-enable-nvd-draft = 启用实验性 NVD 域频率控制
msvdd-vf-reset-draft = 将草稿重置为新鲜运行时值
msvdd-vf-domain-offset = 域频率偏移
msvdd-vf-xbar-domain-offset = XBAR 频率偏移
msvdd-vf-sys-domain-offset = SYS 频率偏移
msvdd-vf-nvd-domain-offset = NVD 频率偏移
msvdd-vf-msvdd-composite = 联动设置三域 MSVDD
msvdd-vf-xbar-msvdd-offset = XBAR MSVDD 映射
msvdd-vf-sys-msvdd-offset = SYS MSVDD 映射
msvdd-vf-nvd-msvdd-offset = NVD MSVDD 映射
msvdd-vf-msvdd-independent-note = 一条物理 MSVDD、三套独立的域映射偏移。联动项会把三者设成同一个值；下面三行保留并编辑各自的原生值。
msvdd-vf-msvdd-range-unavailable = 已读回三个 MSVDD mapping 当前值，但当前驱动/VBIOS/拓扑精确契约没有通过采用测试的实验包络。控件保持禁用；绝对 rail target 上下限不会冒充偏移范围。
msvdd-vf-legend-source-base = STATUS source-base 曲线
msvdd-vf-legend-runtime = STATUS effective 曲线
msvdd-vf-legend-raw-control = 请求的原始 CONTROL
msvdd-vf-legend-constraint-preview = 实测规则预览（非回读）
msvdd-vf-legend-frequency-target = RM targetFreq 字段
msvdd-vf-legend-frequency-actual = RM actualFreq 字段
msvdd-vf-legend-frequency-physical = CLK_MEASURE_FREQ 物理测频
msvdd-vf-propagation = GPC → XBAR 传播（独立的竞争约束）
msvdd-vf-propagation-ratio = 本地 U16.16 比例草稿
msvdd-vf-propagation-enable-experimental = 启用绑定精确契约的实验性传播写入
msvdd-vf-propagation-local-note = CONTROL SET/回读/恢复已经通过，但传播约束是否获胜取决于工况，尚无通用分类。显式启用后只写活动 relation 记录，绝不会重写 XBAR V/F 曲线。
msvdd-vf-propagation-gpc-axis = GPC 频率（MHz）
msvdd-vf-propagation-xbar-axis = XBAR 候选频率（MHz）
msvdd-vf-propagation-runtime-line = 运行时比例
msvdd-vf-propagation-draft-line = 草稿比例
msvdd-vf-propagation-physical-point = 物理回读
msvdd-vf-contract-verified = 已验证
msvdd-vf-contract-quarantined = 只读隔离
msvdd-vf-contract-unsupported = 不支持
msvdd-vf-draft-modified = 已修改的本地草稿
msvdd-vf-draft-runtime = 运行时值或已保存草稿
msvdd-vf-value-unknown = 未知
msvdd-vf-value-unavailable = 不可用
msvdd-vf-value-mixed = 各域不同
msvdd-vf-value-not-applicable = 不适用
msvdd-vf-no-reason = 未报告原因
msvdd-vf-contract-summary = 契约：{ $state } · 新鲜读取距今 { $age } 毫秒 · { $draft } · 驱动 { $driver } · VBIOS { $vbios }
    { $reason }
msvdd-vf-domain-summary = { $domain }：出厂/VBIOS { $factory } MHz · 运行时域请求 { $runtime } MHz · 当前物理时钟 { $physical } · 驱动公布的用户范围 { $min }..{ $max } MHz · 本地请求 { $local } MHz
msvdd-vf-frequency-status = RM CLK_FREQ_DOMAIN STATUS 的 targetFreq/actualFreq 原始字段：{ $target } / { $actual } MHz · 原始 clkSource/flags { $source } / { $flags }（独立新鲜查询；actualFreq 在空闲门控时可明显滞后；两者都不能代替 CLK_MEASURE_FREQ，也不提供候选集合/赢家 ID）
msvdd-vf-frequency-status-unavailable = 新鲜 RM 频率域 STATUS 不可用：{ $reason }
msvdd-vf-msvdd-summary = XBAR/SYS/NVD 联动值：{ $value } · 每个原生映射的精确契约实测包络 { $min }..{ $max } mV（不是厂商安全范围）
msvdd-vf-msvdd-status = MSVDD aggregate 请求/目标：{ $target } mV · current/default { $default } mV · 公开 sensed 字段 { $sensed } · 目标限制 VMIN/reliability/maximum { $vmin }/{ $reliability }/{ $maximum } mV（不是 offset 范围）
msvdd-vf-msvdd-status-unavailable = 新鲜 aggregate MSVDD STATUS 不可用：{ $reason }
msvdd-vf-offset-row = { $domain }：出厂 { $factory } kHz · 域运行时/草稿 { $runtime_domain }/{ $draft_domain } kHz · MSVDD 运行时/草稿 { $runtime_voltage }/{ $draft_voltage } µV · 频点控制 { $point } · 运行时总量 { $total_freq } kHz / { $total_voltage } µV
msvdd-vf-propagation-auto = 自动
msvdd-vf-propagation-override = 覆盖拓扑 { $id }
msvdd-vf-propagation-summary = GPC → XBAR：拓扑 { $topology }（索引 { $index }，{ $mode }）· 关系 { $relation } 类型 { $relation_type } · 运行时 { $runtime_raw } = { $runtime_ratio } · 本地 { $local }
    当前 GPC/XBAR 物理测频：{ $gpc } / { $xbar } · 以当前 GPC 计算的运行时/草稿传播候选：{ $runtime_candidate } / { $draft_candidate }
nvidia-vf-curve-warning =
    电压/频率曲线编辑器依赖于未公开的驱动程序功能。
    对其行为、安全性或可用性不作任何保证。
    <span weight = "heavy" underline = "single">风险自负</span>。
vf-curve-enable-editing = 启用编辑
voltage = 电压
frequency = 频率
vf-active-curve = 有效曲线
vf-base-curve = 基础曲线
vf-curve-visible-range = 可视范围 (%):
vf-curve-visible-range-to = 到
vf-curve-flatten-right = 向右压平曲线
menu = 菜单
daemon-info-heading = 守护进程信息
version-mismatch-description =
    图形用户界面和守护进程间版本不匹配 ({ $gui_version }-{ $gui_commit } 对比 { $daemon_version }-{ $daemon_commit })！
    如果您更新过 LACT ，则您需要重启后台服务：
display-title = 显示 { $identifier }
display-manufacturer = 制造商
display-product-code = 产品代码
display-model = 型号
display-physical-size = 物理大小
display-connection = 连接
display-manufacture-date = 生产日期
close = 关闭
theme = 主题
theme-auto = 自动
preferences = 偏好设置
ui = 用户界面
daemon = 守护进程
about = 关于
hw-queues = 队列
confirm = 确认
error-heading = 错误
color-scheme-auto = 系统
color-scheme-light = 浅色
color-scheme-dark = 深色
power-mizer-mode-auto = 自动
