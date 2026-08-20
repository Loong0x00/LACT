# Blackwell 多域 V/F 与 MSVDD 控制开发指导表

> [!CAUTION]
> 这个替代实现及其大部分文档由 OpenAI Codex 在 Loong0x00 指导下生成，
> 并在实机上编译、回读和测试。它尚未经 LACT 维护者审查或认可，必须作为
> 绑定精确硬件/驱动/固件契约的实验性研究代码对待。英文发布边界见
> [BLACKWELL_MULTI_DOMAIN_VF_EXPERIMENT.md](BLACKWELL_MULTI_DOMAIN_VF_EXPERIMENT.md)。

- 状态：设计基线，尚未授权为稳定硬件控制接口
- 目标平台：GB202，当前已验证环境为 NVIDIA R610.57.04 / VBIOS 98.02.2E.80.50
- 主要范围：XBAR、SYS、NVD 三个 MSVDD 频率域，MSVDD 电压控制，以及 GPC → XBAR 传播关系

本文是实现和验收表，不是硬件安全承诺。所有未完成 adoption test 的 setter 必须保持实验性；未知驱动结构只能进入只读模式。

## 1. 产品边界

| 项目 | 决定 | 实现要求 |
|---|---|---|
| 现有 GPC/NVVDD 编辑器 | 保留 | 不把本功能重做成第二个 GPC 编辑器 |
| 新主视图 | 新增一张 MSVDD V/F 图 | X 轴为 MSVDD 电压，Y 轴为频率 |
| 图中频率域 | XBAR、SYS、NVD | 三根曲线可独立隐藏、选择和编辑 |
| 默认编辑行为 | 一次只编辑一个域 | 未选中的曲线只显示，不出现拖拽点 |
| 直接控制 | XBAR/SYS 频率 offset、MSVDD 复合电压 offset | 使用滑块，不伪装成逐点编辑；MSVDD 滑块同时提交三个 per-domain rail-1 slot |
| NVD 直接控制 | 实验性 | 消费者和 adoption 未确认前，默认隐藏或禁用 setter |
| 跨域关系 | GPC → XBAR propagation ratio | 独立区域显示，不烘焙进 XBAR 曲线 |
| 配置语义 | 保存用户请求的相对控制量 | 不再把最终活动曲线当作用户配置来源 |
| 控制契约绑定 | 精确绑定驱动版本与 VBIOS ROM SHA-256 | 任一变化都使 Blackwell 实验控制失活，禁止自动应用 |
| VBIOS 识别 | 用 ROM SHA-256 检测 | 不依赖 PCI subsystem ID 间接区分 BIOS；无法读取 SHA 时只读 |

## 2. 必须保持独立的状态层

任何后端结构、GUI model 或配置迁移都不得把下列字段合并成一个 `frequency`：

| 层 | 建议字段名 | 来源 | 含义 | 是否持久化 |
|---|---|---|---|---|
| 底层频率基线 | `source_base_freq_khz` | 固件/RM 更底层 bank readback | FactoryOC 之前或更靠近 source 的频率 | 仅快照 |
| 固件有效基线 | `firmware_base_freq_khz` | `vf_tuple_base` 或对应域字段 | 已由 RM/GSP 构建，可能包含 VBIOS FactoryOC | 仅快照 |
| VBIOS 总体偏移 | `vbios_factory_offset_khz` | ROM 解析和/或两层基线差 | 固件带来的整体域偏移 | 保存证据，不作为用户 setter |
| 域整体偏移 | `domain_offset_khz` | domain control GET/SET | 整根曲线的直接用户偏移 | 是 |
| 逐点偏移 | `point_offset_khz[127]` | V/F point control GET/SET | 用户对单个电压点的偏移 | 是 |
| 域电压偏移 | `domain_rail_offset_uv[rail]` | domain control GET/SET | 某个 domain 向对应 rail 提交的电压 request offset | 是 |
| MSVDD 复合滑块 | GUI command，非独立配置字段 | 同时编辑 XBAR/SYS/NVD 的 rail-1 offset | 一个 UI 动作，不是已确认的 native global-rail 字段 | 否 |
| 本地组合请求 | `local_request_freq_khz[127]` | GUI/daemon 派生 | 基线、整体 offset 与逐点 offset 的组合 | 否 |
| 传播目标 | `propagated_target_khz` | propagation topology/status | GPC 关系产生的 XBAR 候选目标 | 仅快照 |
| STATUS 曲线 | `effective_freq_khz[127]` | domain/VF STATUS | 该 STATUS 记录返回的频率/电压曲线；不等于当前物理时钟，也不单独证明所有传播/仲裁层的语义 | 仅快照 |
| 物理频率 | `measured_clock_khz` | 独立硬件测频接口 | 当前工作负载下实际采用的时钟 | 遥测历史 |

组合公式只用于显示请求，不得冒充最终硬件状态：

```text
local_request[v]
    = firmware_base[v]
    + domain_offset
    + point_offset[v]

local_request_voltage[domain][v]
    = firmware_base_voltage[domain][v]
    + domain_rail_offset[domain][rail]

effective[v] = readback_from_firmware_status
```

传播、频率网格、范围、电压、功耗和其他仲裁可能使 `effective != local_request`。

三个 MSVDD 域不是在争夺同一个最终频率。当前联合求解器工作模型是：每个域按自己的曲线把频率请求换算成最低电压需求，共享 rail 取所有消费者需求中的较大者；随后每个域在同一 rail 电压上仍有各自的频率候选和其他约束：

```text
V_request[d] = inverse(local_request_curve[d], requested_frequency[d])
V_MSVDD_target = max(V_request[XBAR],
                     V_request[SYS],
                     V_request[NVD],
                     other_MSVDD_consumers)

frequency_candidate[d] = local_request_curve[d](V_MSVDD_target)
effective_frequency[d] = firmware_arbitrate(frequency_candidate[d], other_limits[d])
```

因此三个原生 MSVDD mapping offset 分别横向移动各自的曲线；“联动设置”只是一次把三个原生值改成同一个值的便利操作，不是第四根曲线，也不是“从三个频率中只选一个”。aggregate target 只能说明共享 rail 当前赢家的结果，不能单独说明是哪个域提出了该需求。

## 3. 已确认的实现事实

| ID | 结论 | 证据等级 | 对实现的约束 |
|---|---|---|---|
| C-01 | 当前 LACT 的淡色 GPC 曲线来自运行时 `vf_tuple_base`，不是直接解析 ROM | Confirmed by source | UI 应标为 firmware baseline，而不是 raw BIOS curve |
| C-02 | 当前 VBIOS 下，127/127 个 GPC 点的 `vf_tuple_base - deeper source base` 都为 `+45 MHz` | Confirmed by readback | `vf_tuple_base` 已包含当前 VBIOS FactoryOC |
| C-03 | VBIOS FactoryOC 在 PERF/PSTATE tuple 构建阶段生效，用户调优是其后的另一层 | Confirmed by ROM/RM differential | BIOS offset 与用户 offset 必须分别显示 |
| C-04 | 当前 LACT 可同时保留 P-State GPU offset 与 127 点 V/F curve | Confirmed by readback | 后端不能把二者做成互斥选项 |
| C-05 | P0/P8 从 `0` 改为 `+150 MHz` 后，LACT 返回的 127 个 V/F 点五个字段全部不变 | Confirmed by A/B | GUI 不得假设驱动会把整体 offset 合进 V/F STATUS |
| C-06 | 当前 GUI 仅用 `gpu_offsets` 的范围限制绘图，不把 offset 加到曲线点 | Confirmed by source | 新 UI 必须显式绘制派生的 composed request |
| C-07 | GPC、XBAR、SYS、NVD 存在独立的 127 点运行时 bank | Confirmed on target stack | schema 和 controller 必须按 domain 索引 |
| C-08 | 当前捕获中 GPC/XBAR 表现出 `+45 MHz` 总体层，SYS/NVD 为 `0` | Confirmed on current VBIOS only | 每个域独立读取；禁止假设所有域共享 FactoryOC |
| C-09 | GPC → XBAR ratio 可 SET 并精确读回 | Confirmed for control object | SET/GET 成功不等于物理 XBAR 已采用该目标 |
| C-10 | NVD bank 可读写，但消费者尚未确认 | Unknown consumer | 允许观察；setter 必须标记实验性 |
| C-11 | XBAR/SYS domain offset 各自位于单个 domain record，不按 P-State 索引；`SYS +15 MHz` 只使 SYS 的 127/127 STATUS 点增加 15 MHz | Confirmed by raw A/B reparse | XBAR/SYS slider 是 domain-wide control，不能复用 GPC P0/P8 map |
| C-12 | rail-by-domain A/B 只采用 GPC→NVVDD、XBAR/SYS/NVD→MSVDD 四个配对 | Confirmed 127/127 points per adopted pairing | rail offset 必须按 domain 保存和读回 |
| C-13 | 当前 R610.57.04 尚无已确认的 native global MSVDD offset 字段 | Unknown field | 简单 MSVDD slider 必须标明为三个 per-domain slot 的复合操作 |
| C-14 | PTX sweep 支持 `XBAR <= min(GPC propagation candidate, local XBAR V/F candidate, other limits)`；六点模型误差不超过 1.5 MHz | Confirmed on tested matrix | ratio 和本地 XBAR request 是竞争约束，不做线性相加 |
| C-15 | 当前 XBAR/SYS/NVD voltage grid 逐点相同，但 flat index ranges 各不相同 | Confirmed by current readback | 图按 voltage 叠加，写入按 `(domain, native point index)` |
| C-16 | `VOLT_RAILS STATUS` 可新鲜读取 NVVDD/MSVDD aggregate request/target 与 target limits；公开 sensed 字段在本机为 0 | Confirmed on pinned R610.57.04 wrapper | target 不标成物理电压，target limits 不冒充 offset 范围 |
| C-17 | XBAR/SYS/NVD 各有独立频率候选，但通过 MSVDD 最高电压需求耦合；不是三个频率互相选胜者 | Working solver model from topology and A/B evidence | UI 同时画三根曲线；aggregate rail target 单独显示，不能替代任一域曲线 |
| C-18 | 当前 private INFO 不公布 per-domain rail-offset 安全范围；这不等于 setter 不存在 | Confirmed API absence, not impossibility | 厂商范围保持 Unknown；只可另设绑定精确契约、经过采用与恢复测试的实验包络 |

## 4. MSVDD 图形界面表单

### 4.1 主图

| 控件/元素 | 必需 | 行为 |
|---|---:|---|
| XBAR 可见开关 | 是 | 仅控制显示，不改变硬件或配置 |
| SYS 可见开关 | 是 | 仅控制显示，不改变硬件或配置 |
| NVD 可见开关 | 是 | 仅控制显示，不改变硬件或配置 |
| 当前编辑域 | 是 | XBAR/SYS/NVD 单选；一次只出现一组拖拽点 |
| Effective 实线 | 是 | 每个可见域一根；数据只能来自 STATUS readback |
| Firmware baseline 淡线 | 是 | 默认只为当前编辑域显示 |
| Local request 虚线 | 是 | 由相对控制量派生；明确标注为 request/prediction |
| Source base | 高级 | 默认隐藏；用于显示 FactoryOC 前后的分层 |
| 当前采用点 | 是 | 同时标记电压、频率和域 |
| 数据状态 | 是 | `fresh`、`stale`、`unsupported`、`readback mismatch` |

### 4.2 曲线样式约定

| 样式 | 唯一语义 |
|---|---|
| 彩色实线 | 固件 STATUS 返回的 effective 曲线 |
| 同色虚线 | 本地组合 request，不保证被采用 |
| 同色淡线 | 固件有效 baseline，可能已包含 VBIOS FactoryOC |
| 灰色细线 | 更底层 source base，仅高级模式显示 |
| 实心点 | 当前编辑域的可编辑点 |
| 空心点 | readback mismatch 或被裁剪的点 |

不得让同一种线型同时表示请求值和实际值。

### 4.3 右侧“当前组成”面板

当前选中域和点必须显示以下字段：

```text
Domain:                  XBAR
Point:                   80 / 950 mV
Source base:             2610 MHz
VBIOS FactoryOC:          +45 MHz
Firmware baseline:       2655 MHz
Domain-wide offset:       +50 MHz
Per-point offset:         +30 MHz
Local composed request:  2735 MHz
Propagated target:       2950 MHz
Effective readback:      2932 MHz
Physical clock:          2928 MHz
Readback age:              84 ms
```

字段不可用时显示 `Unavailable` 和原因，禁止以 `0` 代替未知值。

## 5. 直接滑块表单

| 控件 | 单位 | 作用范围 | 配置层 | 图形反应 | readback |
|---|---:|---|---|---|---|
| XBAR frequency offset | MHz | XBAR 全部有效点 | `domain_offset_khz` | XBAR local-request 虚线整体纵向移动 | 必须读取 control 与 effective |
| SYS frequency offset | MHz | SYS 全部有效点 | `domain_offset_khz` | SYS local-request 虚线整体纵向移动 | 必须读取 control 与 effective |
| NVD frequency offset | MHz | NVD 全部有效点 | `domain_offset_khz` | 实验模式下移动 NVD request | 必须标记 adoption unknown |
| MSVDD composite voltage offset | mV | XBAR/SYS/NVD 三个 per-domain rail-1 offset | 一次完整 control-block RMW | 三根 local-request 曲线同时横向移动 | 必须分别读回三个 slot、三个 STATUS bank 和 aggregate rail target |

滑块实现规则：

- XBAR 与 SYS 必须各自拥有常驻的独立滑块和精确数字输入，切换曲线可见性或当前编辑域不得复用、覆盖另一域的草稿值。
- 滑块变化不得修改 `point_offset[127]`。
- 拖动曲线不得修改 `domain_offset`。
- 同时存在时，右侧面板必须显示两项及其组合值。
- 预览只修改 GUI 派生值；点击 Apply 后才生成控制请求。
- daemon readback 覆盖显示层的 effective 值，但不得覆盖用户尚未提交的草稿。
- MSVDD 简单滑块不是第四个权威配置值；它把三个 per-domain 值改成相同值。
- 三个 per-domain MSVDD offset 不同时，简单滑块显示 `Mixed`，高级模式分别显示实际值。
- 复合 Apply 必须在同一个完整 `0x83c` control-block read-modify-write 中提交；任一目标 domain/mask 缺失时禁止部分提交。
- GUI 必须标明这是 composite logical request，不得命名为 native global-rail setter 或物理 VOUT offset。
- GUI 必须把厂商公布范围与本机精确契约实测包络分开；不得把实测包络描述成硬件安全范围。

## 6. GPC → XBAR propagation ratio 表单

| 字段 | 必需 | 说明 |
|---|---:|---|
| relation source | 是 | `GPC`，只读 |
| relation target | 是 | `XBAR`，只读 |
| topology/control ID | 是 | 显示当前活动拓扑和关系编号 |
| BIOS/default ratio | 是 | 保存首次干净 readback；标明来源 |
| requested ratio | 是 | 十进制显示，同时保留 U16.16 raw 值 |
| readback ratio | 是 | SET 后重新 GET；不使用缓存冒充 |
| propagated target | 是 | 若接口可读，显示计算或固件目标及来源 |
| effective XBAR | 是 | 来自独立状态/测频 |
| mode | 是 | `Auto/Default` 或 `Manual`，不能只靠数值猜测 |

ratio 是离散 U16.16 control，不应只用连续滑块，也不应只给难以探索的十六进制输入。GUI 同时提供滑块与共享 adjustment 的十进制数字输入：滑块用于快速探索，数字框的最小步长为 `1/65536`，旁边始终显示精确 raw 十六进制值。另用独立传递图显示 `x = GPC MHz`、`y = GPC × ratio` 的运行时/草稿候选线及当前 GPC/XBAR 物理测频点；该图不是 MSVDD V/F 图，也不宣称候选线就是实际 XBAR 时钟。

测试矩阵支持以下静态候选显示：

```text
propagated_candidate = normalize_domain(GPC_source * ratio)
local_xbar_candidate = F_xbar(MSVDD) + domain_offset + point_offset
static_upper_envelope = min(propagated_candidate,
                            local_xbar_candidate,
                            other_known_limits)
```

`static_upper_envelope` 是约束诊断，不是 effective 或 physical 预测值。未知约束必须显示为未知，不能为了画出单一结果而省略。

比例控制不得执行以下操作：

- 不得修改或重写 XBAR 127 点曲线。
- 不得把 ratio 导致的候选频率保存成 XBAR 用户 offset。
- 不得以 SET/GET 成功宣称物理生效。
- 不得在关系不活跃或 topology 已变化时沿用旧 relation index。

## 7. 建议配置结构

字段名可以调整，但层次不能丢失：

```yaml
blackwell_control:
  vbios:
    version: 98.02.2E.80.50
    rom_sha256: "..."

  domains:
    xbar:
      frequency_offset_khz: 0
      point_offsets_khz: {}
      rail_offsets_uv:
        msvdd: 0
    sys:
      frequency_offset_khz: 0
      point_offsets_khz: {}
      rail_offsets_uv:
        msvdd: 0
    nvd:
      experimental: true
      frequency_offset_khz: 0
      point_offsets_khz: {}
      rail_offsets_uv:
        msvdd: 0

  rails:
    msvdd:
      ui_control: "composite-domain-offset"
      domains: [xbar, sys, nvd]
      native_global_setter: false

  propagation:
    gpc_to_xbar:
      mode: default
      ratio_u16_16: null
      allow_unverified_propagation_control: false
```

以下内容不得作为用户配置的权威值保存：

- effective 曲线；
- 物理瞬时时钟；
- propagated target；
- 当前 firmware baseline。

这些值可以附在审计快照中。配置还必须保存一份控制契约绑定：

```yaml
contract_binding:
  gpu_uuid: "..."
  pci_device_id: "10de:..."
  driver_version: "610.57.04"
  vbios_rom_sha256: "..."
  libnvidia_api_sha256: "..."
  gsp_firmware_sha256: "..."
  control_methods:
    clk_domains: {get: "0x2080901b", set: "0x2080d01c", size: "0x83c"}
    vf_points: {}
  point_masks: {}
  propagation_topology_fingerprint: "..."
```

`driver_version` 或 `vbios_rom_sha256` 任一变化，都不得自动应用 Blackwell 多域配置。旧配置必须保留为 inactive profile，并提供两种只读预览：保持原相对 offset，或保持原绝对目标；系统不得替用户选择其中一种。

ROM SHA、驱动版本或必要的 control method/structure 信息无法读取时，等同契约不匹配。PCI bus address 不稳定，不能单独作为绑定身份。

### 7.1 契约失配状态机

```text
profile loaded
    -> read current binding
    -> exact match: eligible for normal apply policy
    -> mismatch/unavailable: quarantined read-only
        -> collect fresh baseline/masks/topology
        -> show compatibility diff and both migration previews
        -> explicit user rebind
        -> new profile revision becomes eligible
```

隔离仅作用于本实验性 Blackwell 多域控制，不得阻止 LACT 中无关且已支持的风扇、功耗等配置。处于 `quarantined` 时：

- 不调用任何 multi-domain、MSVDD 或 propagation setter；
- 不以写入 `0`、`default` 或旧快照的方式尝试复位，因为复位本身也是不稳定契约上的写操作；
- 不因 GET 成功、结构大小相同或字段范围相同而自动解除隔离；
- 不删除或改写旧 profile；
- GUI 显示确切失配项、当前只读数据和重新绑定入口。

## 8. Apply 与恢复事务

### 8.1 Apply 前

- [ ] 核对 PCI 设备、GPU UUID、VBIOS version 与 ROM SHA-256。
- [ ] 精确核对驱动版本、userspace control library SHA 和 GSP firmware SHA；任一变化直接进入 `quarantined`，不尝试兼容性猜测写入。
- [ ] 核对 control method、结构大小、mask 和记录数量；无法读取同样进入 `quarantined`。
- [ ] 读取并保存所有将被修改的完整 control block。
- [ ] 读取四个域的 baseline、control、STATUS 和传播 topology。
- [ ] 标记所有非零既有控制量，禁止把残留状态当默认值。
- [ ] 生成变化清单：旧请求、新请求、预期受影响域。
- [ ] 若契约绑定不同，停止自动应用；普通 Apply 确认不能代替显式 rebind。

### 8.2 Apply

- [ ] 相同 control block 内的字段以一次完整 read-modify-write 提交，保留未知字段。
- [ ] MSVDD 复合滑块在一次 `0x83c` RMW 中更新 XBAR/SYS/NVD 三个 rail-1 slot，禁止分三次形成可见中间态。
- [ ] 不同 API 的提交顺序必须由单变量 adoption test 决定；未验证前不声称原子性。
- [ ] 每个 setter 返回后立即执行对应 GET。
- [ ] 不自动重试失败的 SET。
- [ ] 任一步失败时恢复完整快照，而不是只把已知字段写零。

### 8.3 Apply 后

- [ ] 核对 requested control readback。
- [ ] 核对 127 点 effective curve readback。
- [ ] 核对 GPC、XBAR、SYS、NVD 实际频率。
- [ ] 核对 NVVDD/MSVDD request 与 effective voltage。
- [ ] 核对 propagation topology 和 ratio 未意外改变。
- [ ] 报告所有非目标域变化。
- [ ] 显示确认/回滚计时器。
- [ ] 保存带时间戳的 apply receipt 和 restore receipt。

若出现 Xid、GSP 无响应、`NV_ERR_RESET_REQUIRED` 或测频接口失效，停止控制循环；不继续追加 offset，也不循环重试恢复命令。

## 9. 测试矩阵

### 9.1 纯软件测试

- [x] `domain_offset` 改变时，`point_offsets` 数组逐字节不变。
- [x] 单点拖动时，`domain_offset` 不变。
- [x] 切换曲线可见性不生成配置变化。
- [x] 切换当前编辑域不生成配置变化。
- [x] composed request 计算覆盖正负 offset、边界值和频率网格量化。
- [x] `Unavailable` 不会序列化成数值 `0`。
- [x] U16.16 ratio 往返转换逐 raw bit 一致。
- [x] 三个 per-domain MSVDD offset 相等时显示共同值，不同时显示 `Mixed`。
- [x] MSVDD 联动或独立三域 command 都只生成一次完整 control-block write，不生成三个独立 setter。
- [x] 三域 voltage grid 不同的 fixture 仍按 voltage 绘图；native index 保留在 schema 中供未来写入事务使用。
- [x] 驱动版本或 VBIOS SHA 不匹配时，旧配置不会静默采用为当前草稿。
- [x] 契约字段无法读取时进入只读隔离，不执行猜测写入。
- [x] 隔离过程中不存在 multi-domain 写零/reset setter。
- [ ] rebind 创建新的 profile revision，不改写旧 profile。
- [x] effective readback 与用户未提交草稿保持为独立状态层。

### 9.2 假后端测试

- [ ] 模拟整体 offset 不出现在 V/F STATUS，GUI 仍正确画 composed request。
- [ ] 模拟 effective 与 request 不一致，GUI 同时保留两者并标警告。
- [ ] 模拟 topology ID 改变，旧 ratio setter 被拒绝。
- [ ] 模拟仅驱动版本变化，即使结构大小和 mask 未变，全部实验 setter 仍被拒绝。
- [ ] 模拟仅 VBIOS SHA 变化，展示两种迁移预览且不自动选择。
- [ ] 模拟 ROM SHA 读取失败，保留无关 LACT 配置应用但隔离多域控制。
- [ ] 模拟 NVD SET/GET 成功但物理频率不变，UI 显示 `not adopted`。
- [ ] 模拟 MSVDD 复合请求只有部分 slot 被采用，UI 分别显示三个 readback，不伪装成全局成功。
- [ ] 模拟 Apply 中途失败，完整 snapshot 可恢复。

### 9.3 目标 GPU adoption test

每项都必须从完整干净快照开始，单变量执行，并恢复后验证：

| Test ID | 唯一变化 | 必须读回 |
|---|---|---|
| H-01 | XBAR 小幅 frequency offset | XBAR control/status/physical，SYS/NVD/GPC，MSVDD |
| H-02 | SYS 小幅 frequency offset | SYS control/status/physical，XBAR/NVD/GPC，MSVDD |
| H-03 | NVD 小幅 frequency offset | NVD control/status/physical或消费者指标，其他域 |
| H-04 | MSVDD 复合小幅 voltage offset | 三个 per-domain slot、三个 127-point STATUS bank、aggregate target、GPC 不变 |
| H-05 | 单个 XBAR point offset | 目标点、相邻点、整体 offset 保持不变 |
| H-06 | 单个 SYS point offset | 目标点、相邻点、整体 offset 保持不变 |
| H-07 | ratio 小幅变化 | raw ratio、传播目标、physical XBAR、性能正确性 |
| H-08 | curve + domain offset | 两层控制 readback、composed request、effective |
| H-09 | curve + MSVDD offset | 两层控制 readback、有效电压/频率及跨域变化 |
| H-10 | 全部恢复 | 完整 control block、曲线、ratio、物理状态与基线一致 |

探索性测试失败是有效结果。任何 `SET success` 或 `GET equals SET` 都不能替代独立物理测频和工作负载正确性验证。

## 10. UI 验收条件

- [x] 用户能在不打开高级模式时分辨 XBAR、SYS、NVD 三根 effective 曲线。
- [x] 用户能一眼看见当前域的 VBIOS FactoryOC 与自己的 offset。
- [x] 直接 offset 滑块移动后，原始逐点曲线不被改写。
- [x] V/F STATUS 不包含整体 offset 时，图上仍能显示 composed request。
- [x] request 与 effective 不一致时不隐藏差异。
- [x] ratio 的影响与 XBAR 本地曲线分开显示。
- [x] MSVDD 简单滑块明确标为 composite；三个 native 值不一致时显示 `Mixed`。
- [x] NVD consumer 未确认时不会显示“已生效”；域频率仅在显式实验开关下开放 `±15 MHz`，逐点 SET 因新鲜回读不采用而禁用。
- [x] BIOS 或驱动不兼容时仍可只读展示，所有危险 setter 被禁用并说明原因。
- [x] 更新驱动或 VBIOS 后，旧 profile 不会成为当前草稿；未来 setter 仍须增加显式 rebind 流程后才能放行。
- [x] XBAR/SYS 恢复操作使用 apply 前完整 `0x83c` 快照，不使用猜测的零值/default；其余尚未放行的 setter 仍须各自满足此条件。

## 11. 实现阶段

| 阶段 | 内容 | 放行标准 |
|---|---|---|
| Phase 1 | schema、只读四域采集、VBIOS fingerprint、状态分层 | 假后端与真实只读快照一致 |
| Phase 2 | MSVDD 三曲线只读 UI、composition 面板 | 不写 GPU；能解释当前所有非零层 |
| Phase 3 | 本地草稿编辑、composed request 预览 | slider/curve/ratio 无交叉污染 |
| Phase 4 | XBAR/SYS 单变量 setter 与完整恢复 | adoption tests H-01/H-02/H-10 通过 |
| Phase 5 | MSVDD voltage 与组合控制 | H-04/H-08/H-09 通过 |
| Phase 6 | propagation ratio 高级控制 | 默认只读；完整 CONTROL adoption/restore 后仅可显式 opt-in，物理 adoption 仍单独标注 |
| Phase 7 | NVD setter | 确认消费者和 correctness 指标后放行 |

### 当前分支实现状态

- Phase 1：已实现 INFO-driven 四域只读采集、source/effective/control/total-offset 分层、快照时间，以及 driver/VBIOS ROM/lib/GSP 指纹状态机。CLK_DOMAINS INFO 的每域用户频率范围和 Factory/VBIOS offset 均来自新鲜 GET，GPC/XBAR/SYS/NVD 当前物理频率由 `CLK_MEASURE_FREQ` 独立读取；NVVDD/MSVDD aggregate request/target、公开 sensed 字段及 target limits 由完整 library-hash 约束的 `VOLT_RAILS STATUS` wrapper 新鲜读取。target limits 是 rail target 的可靠性/最大/VMIN 限制，不是 per-domain rail-offset 范围；当前 ABI 仍未导出厂商 per-domain rail-offset 范围。活动 propagation topology、GPC→XBAR first-hop relation 和 U16.16 runtime ratio 同样来自新鲜 INFO/STATUS/CONTROL，并以不含 ratio 控制值的 topology fingerprint 加入配置契约。驱动 ABI 变化时不调用私有 RM 方法；仅 VBIOS 变化时允许重新发现只读 topology，但保持 `quarantined`。
- Phase 2：已实现独立 MSVDD 窗口，XBAR/SYS/NVD effective 实线与 source-base 淡虚线可独立隐藏，旁边显示 domain、point、rail 和 runtime-total offset；不把 total 冒充纯 VBIOS offset。
- Phase 3：已实现相对配置 schema、三域 MSVDD 原生值与联动快捷值、精确契约匹配、XBAR/SYS/NVD 本地域 offset 和逐点草稿、当前编辑域的 composed-request 虚线，以及独立的 GPC→XBAR U16.16 ratio 草稿。XBAR/SYS 的全域 offset 使用相互独立的常驻滑块与数字输入；NVD 域频率仅在显式实验开关下开放实测 `±15 MHz` 包络。ratio 使用共享 adjustment 的滑块、精确数字输入和 raw hex 显示，并以单独的 GPC→XBAR 传递图对比运行时/草稿候选和当前物理测频点。ratio 不烘焙进 XBAR 曲线；MSVDD 提供 XBAR/SYS/NVD 三个独立映射滑块，联动项只是一次性把三者设成相同值；所有 MSVDD 控件只接受绑定当前完整契约的独立实测包络，不用 aggregate target limits 猜范围。新鲜 effective readback 不覆盖未提交草稿；驱动、VBIOS 或 topology fingerprint 改变则立即丢弃活动草稿采用资格。草稿可随配置序列化。
- Phase 4：已实现仅限 XBAR/SYS 域频率偏移的守护进程写入事务：每次由 fresh INFO 校验范围，完整保存 `0x83c` preimage，只改目标域 offset 字节，SET 后要求完整 control block 精确回读，失败时立即恢复完整 preimage。配置回滚会先恢复原块再应用旧请求。驱动、VBIOS、库、GSP 或 topology fingerprint 任一不匹配时跳过该实验控制而不阻塞无关 LACT 配置。2026-08-17 使用本分支二进制在 L2/PTX 校验负载下完成多轮 `+15 MHz` 单变量事务：XBAR/SYS 的 127/127 STATUS 点均精确增加 `15 MHz`，独立物理测频在首轮分别增加 `13.610 MHz` 和 `13.720 MHz`；负载覆盖 170/170 SM、0 错误。加入 rail 遥测后的复测还确认两域 baseline/applied/restored 的 aggregate MSVDD target 均为 `995 mV`，即该小幅频率请求没有改变当时的 rail winner。每次恢复以及最终 `0x83c` 控制块均与 preimage 逐字节相同，恢复后四域 offset 均为 `0 kHz`，测试窗口无 Xid/GSP/AER。测试不再要求动态 V/F STATUS 在负载期间逐字段回到毫秒前值；恢复硬门槛是完整控制 preimage、域控制和频点控制精确一致。
- Phase 5：已实现跨 `CLK_DOMAINS` 与 `CLK_VF_POINTS` 的事务编译器：XBAR/SYS/NVD domain offset、XBAR/SYS 稀疏 point offset 与 XBAR/SYS/NVD rail-1 offset 分别在完整 `0x83c` domain preimage 和两个完整 127-point V/F preimage 上组合；两个 RM 对象不是伪装成一个原生 SET，而是顺序提交、逐对象完整回读，任一失败即逆序恢复两份 preimage。H-04 最初确认联动 MSVDD `-1/+1 mV` 两端均被三域 127/127 STATUS 点采用并精确恢复。随后在同一精确契约上把联动端点扩大到 `-50/+50 mV`：两端仍被 XBAR/SYS/NVD 三个 control slot 和各自 127/127 STATUS 点精确采用，最终完整 `0x83c` preimage SHA 恢复一致，GPC/NVVDD 不变，内核无 Xid/GSP/AER；空载 aggregate target 保持 `880 mV`，所以该结果证明 control/STATUS adoption 和恢复，不证明负载稳定性或物理 rail 已移动。单域 `+5 mV` 已进一步通过正式生产事务编译器逐域采用和恢复，确认三个原生 mapping 可独立组合；完整 final/original control SHA 一致。H-05/H-06 确认 XBAR/SYS 点 0 的 `-15/+15 MHz` 两端只改变目标点，邻点、其他 bank 和 domain control 不变，两份最终 preimage SHA 均等于 original。最终在 8 秒 L2 负载下完成 H-08/H-09 组合：XBAR/SYS domain 各 `+15 MHz`、XBAR 点 0 `+15 MHz`、SYS 点 0 `-15 MHz`、三域 MSVDD `+1 mV` 同时采用；目标点分别得到 domain+point 的 `+30/0 MHz` 合成结果，其余 XBAR/SYS 点为 `+15 MHz`，三域全部点横移 `+1 mV`，GPC 不变。负载 1243 轮覆盖 170/170 SM、0 错误，aggregate target 保持 `995 mV`，domain/VF 两份 final preimage 都逐字节等于 original，内核告警为 0。厂商 point/MSVDD 范围仍为 Unknown；`-50..+50 mV` 只是当前完整契约通过采用/恢复的 MSVDD 实验包络，不能外推成厂商安全范围。
- Phase 6：已实现 relation CONTROL 的完整 preimage、活动 relation 单字段编译、SET/readback 和逆序跨对象恢复，并在 L2 负载下测试 `0xe620`、`0xe560`、`0xe760` 与 `0xf333≈0.95`。所有 control 均精确采用并恢复，domain/VF 对象不变，四轮负载均覆盖 170/170 SM、0 错误、无内核告警；但小端点的 XBAR 均值变化约 `-1.8/-1.6 MHz`，0.95 也仅约 `+0.86 MHz`，不足以排除负载抖动或证明当前工况的物理传播约束获胜。因此 `physical_adoption_validated=false` 仍如实保留，默认 GUI 不可编辑；用户必须在精确 driver/VBIOS/ROM/lib/GSP/topology 契约下显式启用 `allow_unverified_propagation_control`，且只能在已测试的 `0xe560..0xf333` 包络内写入。该 opt-in 只承认 relation CONTROL adoption/readback/restore，不宣称传播约束在当前工况获胜，也不会改写 XBAR V/F 曲线。任何契约变化都会使配置失配并阻止自动应用。
- Point CONTROL 范围复核：Phase 5 的 `-15..+15 MHz` 是当时已探测端点，不是能力上限。2026-08-17 对 XBAR/SYS 原生点 96 逐一事务测试 `±30/60/120/240/480/1000 MHz`，两域所有请求都在目标 CONTROL 字段精确回读，非目标 CONTROL 不变，24 次逐笔恢复与最终 V/F/domain preimage 全部逐字节一致，窗口内无 Xid/GSP/AER。当前精确契约据此采用至少 `-1000..+1000 MHz` 的 CONTROL 包络，但这不是稳定范围。STATUS 同时证明频点不是独立线性点：抬高目标会向右压平；当目标相对前点过陡时会向左传播，使已观察到的相邻上升不超过 `390 MHz`。降低目标的 CONTROL 虽精确采用，effective 值仍会受前点单调下界限制。GUI 因此分别显示可拖动的 raw CONTROL 虚线和基于该观察的 constraint preview 实线；后端和 GUI 还按 fresh source/total/domain 状态逐点收紧负向下界，拒绝生成负的 raw frequency。最终权威仍是 Apply 后的新鲜回读。
- Phase 7：NVD 域频率 `+15 MHz` 已通过正式事务 SET、127/127 STATUS 位移、完整 preimage 恢复和无内核告警验证，因此只在显式实验开关下开放绝对 `-15..+15 MHz` 小包络；空闲物理测频受门控波动，仍不宣称消费者/正确性指标已经闭合。NVD point 96 的 `-15/+15 MHz` 两向探测均出现“瞬时 SET/CONTROL 校验通过、下一次新鲜 CONTROL/STATUS 回到 0、effective/total 不动”，所以生产编译器和 GUI 继续禁用 NVD 逐点写入。
- MSVDD/XBAR A-B-A 物理复核：使用持续 25 秒的 L2 校验负载，在负载内部各采样 3 秒 A1/B/A2。复合 `+20 mV` 单独使用时，相对 A1/A2 均值，GPC `+0.04%`，XBAR/SYS/NVD 分别 `-1.78/-1.94/-2.31%`；复合 `-20 mV` 时 GPC `-0.01%`，XBAR/SYS/NVD 分别 `+0.13/+0.24/+0.49%`，显示负向收益受量化/仲裁截断，并非正向结果的线性镜像。在旧数据候选 `XBAR +450 MHz / MSVDD +20 mV` 下，当前复合路径把物理 XBAR 从 A 均值 `2412.434 MHz` 提到 `2820.043 MHz`（`+407.608 MHz/+16.90%`），GPC 仅 `-0.05%`，但 SYS/NVD 分别下降 `1.93/2.01%`；旧单 XBAR-domain 电压槽的游戏 A-B-A 中 SYS 基本不变，因此该差异是复合三域 slider 必须向用户暴露的语义，而不能伪装成只给 XBAR 加稳定余量。三次 25 秒负载均覆盖 170/170 SM、0 错误，domain/VF final preimage 与 original 逐字节一致，窗口内无 Xid/GSP/AER。该结果是短时物理采用与正确性证据，不是长期稳定资格。
- Phase 9 同步隐藏态采样与正式 UI 闭环：A1/B/A2 的每条 telemetry 现在同步包含四域物理测频、aggregate MSVDD target、voltage PMUMON、type-9 VF relation 13..17、已知 PERF limit `0x41/42/43/46/48/4d/e9/ea`、PERF-CF controller-min `0xd0/d1/d2`、官方 `0x20801037` programmed GPC/DRAM/NVD/active-GPC PMUMON，以及 `0x20809062` 的四域 `actual/target/clock_source/flags`；完整格式为 79 列。`0x9062` 的 20-byte record 布局由当前 runtime 与同代 MODS 的 `clkDomain/actualFreq/targetFreq/clkSource/flags` 精确日志交叉确认。该查询现已从测试采样器提升为正式 schema/daemon 路径；MSVDD 图在 fresh aggregate target 的横坐标上分别画 RM `targetFreq`、RM `actualFreq` 和独立 `CLK_MEASURE_FREQ`，并在文本中明确三次读取非原子、空闲门控/采样延迟可能产生差异。L2 下 physical/actual/target 约为 GPC `3190/3187/3195`、XBAR `2414/2414/2427`、SYS `2402/2398/2407`、NVD `2276/2286/2299 MHz`，纯 NVENC target 则为 `2580/2317/2302/2197 MHz`。这证明四域的两个 workload-conditioned RM STATUS 字段可见，但不将任一字段重命名为物理频率或最终 grant。它仍不是 simultaneous candidate set 或 binding client ID；当前四域 `clock_source/flags=0` 也不能改名为 winner。voltage PMUMON 仍只提供 aggregate rail 通道，不是十个 voltage-request slot 的 dump。完整 PERF-limit inventory 已排除漏猜 SYS ID，`d2` 也被 VRAM/video 对照证明只是 state-dependent NVD controller-min endpoint。relation、PERF endpoint、domain target 三层在求解器中保持独立语义。
- Phase 9 负载只读判别：4 秒 L2 内 GPC 实频均值 `3192.617 MHz`，已知 `0x43` candidate 为 `3195 MHz`；XBAR 已知较低 candidate `0xea=2722 MHz`，物理 XBAR 却只有 `2417.612 MHz`，证明 candidate 最小值仍不是 final grant，后续 V/F/传播/shared-rail 或未观测约束继续生效。同一 355 ms bracket 中 relation 和八条 PERF limit 不变，aggregate MSVDD target 却从 `1000` 降到 `995 mV`，所以 voltage request winner 仍是独立缺失态，不能由这些 clock candidates 反推。
- Phase 9 单域 MSVDD 因果判别：在同一 25 秒 L2 正确性负载内，测试专用入口依次只把 XBAR、SYS、NVD 各自 rail-1 offset 从 `0` 改为 `+5 mV`，每组均为 1.2 秒 A1/B/A2，并对完整 domain CONTROL 做 SET 后全块回读及恢复后逐字节比对。B 相位只有被改域的 `0x9062 targetFreq` 原始字段下降一档并在 A2 恢复：XBAR `2422→2415→2422 MHz`、SYS `2407→2400→2407 MHz`、NVD `2295→2287→2295 MHz`；其他域的同一字段不动。这直接证明三个 offset 是在一条物理 MSVDD 上分别平移三套域映射，不能在数据模型中合并成“XBAR 电压”；这个 A/B 本身不把 `targetFreq` 重命名为物理时钟或 winner。aggregate MSVDD 大部分保持 `995 mV`；XBAR/NVD B 的四行 `1000 mV` 跳变也在 13 秒无 SET 对照中原样出现（4/105），因此不是 winner 证据。当前生产 UI 仍采用明确标注的复合三域 offset；若未来暴露独立高级控制，必须说明共享 rail、各域 target 反向移动及 winner 未观测。回执：`/home/user/rt_5090_project/single_domain_msvdd_aba_root_20260817.Wo2MGs/RESULTS.md`。
- Phase 9 voltage winner 可观测性闭合：当前 R610 descriptor 中存在的 `b201/b202/b205/b207/b209/b210/b211/b212/b213/b214/b216/b217/b218` 全部按当前精确 payload size 做了只读查询；返回面覆盖两轨 aggregate、四个 voltage device、公开 policy/controller 与 PMU/CLVC telemetry，但没有 `active/deferred` 10-bit mask、`10×16` request record 或 winner ID。`b214` 中看似 11 槽的记录经 handler `0x017d91e8→0x018151d8` 和字段形状证明为 raw code/µV/valid telemetry 三元组，不是 request client。两个内部状态可交换 client 1/client 3 的赢家而保持同一 `880 mV` aggregate 与相同量化 target；该反例已成为求解器测试。因此 retail GET 输出到 winner ID 的逆问题在信息论上不可辨识，发布界面不得声称显示赢家；继续恢复它需要新的 slot dump/instrumentation，而不是更多 aggregate 采样。
- CLK client V/F 负对照：`0x2080902b` 的 127 点 GPC STATUS 是主 `0x20809022` effective 曲线的分层视图，不是另一组 winner。125 个非 sentinel 点的 `freq0` 与主 effective 逐点相等；127/127 个 `freq1` 都等于主 source-base `+45 MHz`，两组电压也 127/127 相等。它独立确认当前 VBIOS/firmware `+45 MHz` 层，并暴露 client CONTROL offset 与网格余量，但没有多 candidate、binding client 或 final physical grant，因而不重复塞进约 100 ms telemetry 热循环。

默认忽略的 `live_multi_domain_read_smoke` 会在目标机执行 INFO/STATUS/CONTROL 只读路径并打印每域的动态首末点；`live_blackwell_voltage_rail_status` 独立验证 pinned wrapper 的两个 rail record；二者都不包含 SET。所有 live SET test 都需要各自的显式环境变量和既有回执目录双门控，普通测试命令不会触发 private SET。Phase 4 真机回执位于 `/home/user/rt_5090_project/lact_phase4_h01_h02_loaded_20260817.zZDIwe/RESULTS.md`；Phase 5 H-04 回执位于 `/home/user/rt_5090_project/lact_phase5_h04_20260817.jFv6mI/RESULTS.md`，domain/MSVDD 组合回执位于 `/home/user/rt_5090_project/lact_phase5_combined_loaded_20260817.I5w72y/RESULTS.md`，逐点端点回执位于 `/home/user/rt_5090_project/lact_phase5_vf_points_20260817.Rf69sW/RESULTS.md`，完整 point/domain/MSVDD 组合回执位于 `/home/user/rt_5090_project/lact_phase5_full_combined_loaded_20260817.nQVdDk/RESULTS.md`。

Phase 6 ratio 控制/恢复与未决物理采用回执位于 `/home/user/rt_5090_project/lact_phase6_ratio_loaded_20260817.FsNRZN/RESULTS.md`。

XBAR/SYS point CONTROL 范围复核与约束传播回执位于 `/home/user/rt_5090_project/lact_phase7_vf_point_range_20260817.PD4r93/RESULTS.md`。
改完正式编译器后不带测试范围覆盖的 `±1000 MHz` 四笔最终采用/恢复复验位于 `/home/user/rt_5090_project/lact_phase7_vf_point_final_20260817.4hMZDs/RESULTS.md`。

复合 MSVDD `-50/+50 mV` 采用/恢复回执位于 `/home/user/rt_5090_project/lact_phase8_msvdd50_20260817.D1wI6X/RESULTS.md`。

生产事务编译器的 XBAR/SYS/NVD 单域 `+5 mV` 采用/恢复回执位于 `/home/user/rt_5090_project/lact_independent_msvdd_production_20260817.BHKv9b/`；original/final domain CONTROL SHA 均为 `2caf4cd0ab7bcf18400926dbf37d787f3a0d3cda95db32c7865eeb05a7ea9b0b`。NVD 域频率 `+15 MHz` 成功与 NVD point 96 `±15 MHz` 新鲜回读不采用的判别回执位于 `/home/user/rt_5090_project/lact_nvd_controls_20260817.iZlKUI/`。

持续 L2 下的复合 `+20/-20 mV` 以及 `XBAR +450 MHz / 复合 MSVDD +20 mV` A-B-A 回执分别位于 `/home/user/rt_5090_project/lact_phase9c_msvdd20_only_aba_20260817.qEDzsU/RESULTS.md`、`/home/user/rt_5090_project/lact_phase9d_msvdd_minus20_only_aba_20260817.TMlqY0/RESULTS.md` 和 `/home/user/rt_5090_project/lact_phase9b_msvdd20_xbar450_aba_20260817.b5OoCx/RESULTS.md`。

Phase 9 的 relation/PERF 同步只读负载判别回执位于 `/home/user/rt_5090_project/phase9_private_status_read_probe_20260817.Ve5wxm/RESULTS.md`；voltage PMUMON 静态路径、paired rail readback 与只读负载回执位于 `/home/user/rt_5090_project/phase9_voltage_pmumon_probe_20260817.YSxUzm/RESULTS.md`。

完整 PERF-limit `0x00..0xff` runtime/static inventory、batch/持久 session 判别与 55 列同步采样回执位于 `/home/user/rt_5090_project/phase9_perf_limit_inventory_20260817.Rg1EsO/RESULTS.md`。

官方 programmed-NVD、四域 actual/target/source/flags 与 idle/L2/compute/VRAM/NVDEC/NVENC/transcode 的 79 列只读矩阵位于 `/home/user/rt_5090_project/nvd_sys_workload_matrix_20260817.nyD453/RESULTS.md`。

## 12. 当前禁止的捷径

- 不把 `vf_tuple_base` 命名为“原始 BIOS 曲线”。
- 不把 P-State/domain offset 烘焙进保存的 127 点用户曲线。
- 不因为 offset 滑块非零就平移 effective 实线；effective 只能来自 readback。
- 不因为三域共享 MSVDD 就合并 XBAR/SYS/NVD 曲线。
- 不把三个 per-domain MSVDD request 虚构成已确认的 native global-rail 字段。
- 不把 propagation candidate 与本地 XBAR offset 线性相加成 final clock。
- 不把 GPC → XBAR ratio 当作 XBAR offset。
- 不把 ROM version string 当作唯一 VBIOS 身份。
- 不跨驱动版本或 VBIOS SHA 自动沿用实验控制授权。
- 不把结构大小/mask 看似相同当作跨版本稳定契约证明。
- 不在契约失配时自动写零、reset 或恢复旧 preimage。
- 不对未知驱动结构尝试“最佳猜测”写入。
- 不用命令成功、对象回读或 UI 标签代替物理采用证据。
