use amdgpu_sysfs::gpu_handle::{PerformanceLevel, PowerLevelKind};
use indexmap::IndexMap;
use nvml_wrapper::enums::device::PowerMizerMode;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::{
    FanControlMode, FanCurveMap, NvidiaClockDomain, NvidiaPrivateApiContract,
    NvidiaPrivateApiState, NvidiaThermalOptions, PmfwOptions, ProfileRule, default_fan_curve,
    request::{ClockspeedType, SetClocksCommand},
};

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub gpus: IndexMap<String, GpuConfig>,
    pub rule: Option<ProfileRule>,
    #[serde(default, skip_serializing_if = "ProfileHooks::is_empty")]
    pub hooks: ProfileHooks,
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProfileHooks {
    pub activated: Option<String>,
    pub deactivated: Option<String>,
}

impl ProfileHooks {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct GpuConfig {
    #[serde(default)]
    pub fan_control_enabled: bool,
    pub fan_control_settings: Option<FanControlSettings>,
    #[serde(default, skip_serializing_if = "PmfwOptions::is_empty")]
    pub pmfw_options: PmfwOptions,
    #[serde(default, skip_serializing_if = "NvidiaThermalOptions::is_empty")]
    pub nvidia_thermal_options: NvidiaThermalOptions,
    pub power_mizer_mode: Option<PowerMizerMode>,
    pub power_cap: Option<f64>,
    pub performance_level: Option<PerformanceLevel>,
    #[serde(default, flatten)]
    pub clocks_configuration: ClocksConfiguration,
    pub power_profile_mode_index: Option<u16>,
    /// Outer vector is for power profile components, inner vector is for the heuristics within a component
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_power_profile_mode_hueristics: Vec<Vec<Option<i32>>>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub power_states: IndexMap<PowerLevelKind, Vec<u8>>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ClocksConfiguration {
    pub min_core_clock: Option<i32>,
    pub min_memory_clock: Option<i32>,
    pub min_voltage: Option<i32>,
    pub max_core_clock: Option<i32>,
    pub max_memory_clock: Option<i32>,
    pub max_voltage: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        deserialize_with = "int_map::deserialize"
    )]
    pub gpu_clock_offsets: IndexMap<u32, i32>,
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        deserialize_with = "int_map::deserialize"
    )]
    pub mem_clock_offsets: IndexMap<u32, i32>,
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        deserialize_with = "int_map::deserialize"
    )]
    pub gpu_vf_curve: IndexMap<u8, CurvePoint>,
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        deserialize_with = "int_map::deserialize"
    )]
    pub mem_vf_curve: IndexMap<u8, CurvePoint>,
    pub voltage_offset: Option<i32>,
    pub voltage_boost: Option<i32>,
    /// Experimental Blackwell controls are kept outside the legacy Nvidia
    /// fields so contract quarantine cannot reinterpret an existing profile.
    pub blackwell_control: Option<BlackwellControlConfiguration>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BlackwellControlConfiguration {
    pub contract_binding: BlackwellContractBinding,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub domains: IndexMap<NvidiaClockDomain, BlackwellDomainConfiguration>,
    pub gpc_to_xbar_ratio_u16_16: Option<u32>,
    /// Explicit opt-in for a propagation setter whose CONTROL adoption and
    /// restoration are verified, but whose physical winning conditions are
    /// workload-dependent and not yet generally classified.
    #[serde(default)]
    pub allow_unverified_propagation_control: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BlackwellContractBinding {
    pub driver_version: String,
    pub vbios_version: String,
    pub vbios_rom_sha256: String,
    pub nvidia_api_sha256: String,
    pub gsp_firmware_sha256: String,
    #[serde(default)]
    pub propagation_topology_fingerprint: String,
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BlackwellDomainConfiguration {
    pub frequency_offset_khz: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "IndexMap::is_empty",
        deserialize_with = "int_map::deserialize"
    )]
    pub point_offsets_khz: IndexMap<u16, i32>,
    pub msvdd_offset_uv: Option<i32>,
    #[serde(default)]
    pub experimental: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositeOffsetState {
    Common(i32),
    Mixed,
}

impl BlackwellControlConfiguration {
    /// A simple MSVDD slider is one composite draft operation over three
    /// authoritative per-domain values, never a fourth persisted rail field.
    pub fn set_composite_msvdd_offset(&mut self, offset_uv: i32) {
        for domain in [
            NvidiaClockDomain::Xbar,
            NvidiaClockDomain::Sys,
            NvidiaClockDomain::Nvd,
        ] {
            self.domains.entry(domain).or_default().msvdd_offset_uv = Some(offset_uv);
        }
    }

    pub fn composite_msvdd_offset(&self) -> Option<CompositeOffsetState> {
        let values = [
            NvidiaClockDomain::Xbar,
            NvidiaClockDomain::Sys,
            NvidiaClockDomain::Nvd,
        ]
        .map(|domain| self.domains.get(&domain)?.msvdd_offset_uv);
        let [Some(xbar), Some(sys), Some(nvd)] = values else {
            return None;
        };
        Some(if xbar == sys && sys == nvd {
            CompositeOffsetState::Common(xbar)
        } else {
            CompositeOffsetState::Mixed
        })
    }
}

impl BlackwellContractBinding {
    pub fn from_runtime(runtime: &NvidiaPrivateApiContract) -> Option<Self> {
        if runtime.state != NvidiaPrivateApiState::Verified {
            return None;
        }
        Some(Self {
            driver_version: runtime.driver_version.clone()?,
            vbios_version: runtime.vbios_version.clone()?,
            vbios_rom_sha256: runtime.vbios_rom_sha256.clone()?,
            nvidia_api_sha256: runtime.nvidia_api_sha256.clone()?,
            gsp_firmware_sha256: runtime.gsp_firmware_sha256.clone()?,
            propagation_topology_fingerprint: runtime.propagation_topology_fingerprint.clone()?,
        })
    }

    /// Automatic application is eligible only after every persisted identity
    /// field exactly matches a fully verified current runtime contract.
    pub fn matches_runtime(&self, runtime: &NvidiaPrivateApiContract) -> bool {
        runtime.state == NvidiaPrivateApiState::Verified
            && runtime.driver_version.as_deref() == Some(self.driver_version.as_str())
            && runtime.vbios_version.as_deref() == Some(self.vbios_version.as_str())
            && runtime.vbios_rom_sha256.as_deref() == Some(self.vbios_rom_sha256.as_str())
            && runtime.nvidia_api_sha256.as_deref() == Some(self.nvidia_api_sha256.as_str())
            && runtime.gsp_firmware_sha256.as_deref() == Some(self.gsp_firmware_sha256.as_str())
            && runtime.propagation_topology_fingerprint.as_deref()
                == Some(self.propagation_topology_fingerprint.as_str())
    }
}

impl ClocksConfiguration {
    pub fn apply_clocks_command(&mut self, command: &SetClocksCommand) {
        let value = command.value;
        match command.r#type {
            ClockspeedType::MaxCoreClock => self.max_core_clock = value,
            ClockspeedType::MaxMemoryClock => self.max_memory_clock = value,
            ClockspeedType::MaxVoltage => self.max_voltage = value,
            ClockspeedType::MinCoreClock => self.min_core_clock = value,
            ClockspeedType::MinMemoryClock => self.min_memory_clock = value,
            ClockspeedType::MinVoltage => self.min_voltage = value,
            ClockspeedType::VoltageOffset => self.voltage_offset = value,
            ClockspeedType::VoltageBoost => self.voltage_boost = value,
            ClockspeedType::GpuClockOffset(pstate) => match value {
                Some(value) => {
                    self.gpu_clock_offsets.insert(pstate, value);
                }
                None => {
                    self.gpu_clock_offsets.shift_remove(&pstate);
                }
            },
            ClockspeedType::MemClockOffset(pstate) => match value {
                Some(value) => {
                    self.mem_clock_offsets.insert(pstate, value);
                }
                None => {
                    self.mem_clock_offsets.shift_remove(&pstate);
                }
            },
            ClockspeedType::GpuVfCurveClock(point) => {
                self.gpu_vf_curve.entry(point).or_default().clockspeed = value;
            }
            ClockspeedType::GpuVfCurveVoltage(point) => {
                self.gpu_vf_curve.entry(point).or_default().voltage = value;
            }
            ClockspeedType::MemVfCurveClock(point) => {
                self.mem_vf_curve.entry(point).or_default().clockspeed = value;
            }
            ClockspeedType::MemVfCurveVoltage(point) => {
                self.mem_vf_curve.entry(point).or_default().voltage = value;
            }
            ClockspeedType::Reset => {
                *self = ClocksConfiguration::default();
            }
        }
    }
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CurvePoint {
    pub voltage: Option<i32>,
    pub clockspeed: Option<i32>,
}

mod int_map {
    use indexmap::IndexMap;
    use serde::{Deserialize, Deserializer, de::Error};
    use serde_json::Value;
    use std::hash::Hash;
    use std::str::FromStr;

    pub fn deserialize<'a, D, K, V>(deserializer: D) -> Result<IndexMap<K, V>, D::Error>
    where
        D: Deserializer<'a>,
        K: Deserialize<'a> + Hash + Eq + TryFrom<i64> + FromStr,
        V: Deserialize<'a>,
    {
        let map: IndexMap<Value, V> = IndexMap::deserialize(deserializer)?;

        map.into_iter()
            .map(|(key, value)| {
                let parsed_key = match &key {
                    Value::Number(number) => number.as_i64().and_then(|val| K::try_from(val).ok()),
                    Value::String(s) => s.parse::<K>().ok(),
                    _ => None,
                };
                let key =
                    parsed_key.ok_or_else(|| D::Error::custom(format!("Invalid key {key}")))?;

                Ok((key, value))
            })
            .collect()
    }
}

impl GpuConfig {
    pub fn is_core_clocks_used(&self) -> bool {
        self.clocks_configuration != ClocksConfiguration::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FanCurve(pub FanCurveMap);

impl Default for FanCurve {
    fn default() -> Self {
        Self(default_fan_curve())
    }
}

#[skip_serializing_none]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FanControlSettings {
    #[serde(default)]
    pub mode: FanControlMode,
    #[serde(default = "default_fan_static_speed")]
    pub static_speed: f32,
    pub temperature_key: String,
    pub interval_ms: u64,
    pub curve: FanCurve,
    pub spindown_delay_ms: Option<u64>,
    pub change_threshold: Option<u64>,
    pub auto_threshold: Option<u64>,
}

impl Default for FanControlSettings {
    fn default() -> Self {
        Self {
            mode: FanControlMode::default(),
            static_speed: default_fan_static_speed(),
            temperature_key: "edge".to_owned(),
            interval_ms: 500,
            curve: FanCurve(default_fan_curve()),
            spindown_delay_ms: None,
            change_threshold: None,
            auto_threshold: None,
        }
    }
}

pub fn default_fan_static_speed() -> f32 {
    0.5
}

#[cfg(test)]
mod tests {
    use super::{
        BlackwellContractBinding, BlackwellControlConfiguration, CompositeOffsetState, GpuConfig,
    };
    use crate::{NvidiaClockDomain, NvidiaPrivateApiContract, NvidiaPrivateApiState};

    #[test]
    fn deserialize_config_json() {
        let data = r#"{"fan_control_enabled":false,"fan_control_settings":{"mode":"curve","static_speed":0.5938412,"temperature_key":"edge","interval_ms":500,"curve":{"40":0.3,"50":0.35,"60":0.5,"70":0.75,"80":1.0},"spindown_delay_ms":1000,"change_threshold":2},"power_cap":318.0,"gpu_clock_offsets":{"0":-64}}"#;
        let config: GpuConfig = serde_json::from_str(data).unwrap();
        assert_eq!(
            -64,
            *config
                .clocks_configuration
                .gpu_clock_offsets
                .get(&0)
                .unwrap()
        );
    }

    #[test]
    fn composite_msvdd_draft_preserves_three_authoritative_values() {
        let mut config = BlackwellControlConfiguration::default();
        config.set_composite_msvdd_offset(12_000);
        assert_eq!(
            config.composite_msvdd_offset(),
            Some(CompositeOffsetState::Common(12_000))
        );
        config
            .domains
            .get_mut(&NvidiaClockDomain::Sys)
            .unwrap()
            .msvdd_offset_uv = Some(11_000);
        assert_eq!(
            config.composite_msvdd_offset(),
            Some(CompositeOffsetState::Mixed)
        );
    }

    #[test]
    fn point_draft_does_not_change_domain_offset() {
        let mut config = BlackwellControlConfiguration::default();
        let domain = config.domains.entry(NvidiaClockDomain::Xbar).or_default();
        domain.frequency_offset_khz = Some(50_000);
        domain.point_offsets_khz.insert(17, 30_000);
        assert_eq!(domain.frequency_offset_khz, Some(50_000));
    }

    #[test]
    fn contract_binding_rejects_quarantine_and_fingerprint_changes() {
        let binding = BlackwellContractBinding {
            driver_version: "610.57.04".to_owned(),
            vbios_version: "98.02.2E.80.50".to_owned(),
            vbios_rom_sha256: "rom".to_owned(),
            nvidia_api_sha256: "api".to_owned(),
            gsp_firmware_sha256: "gsp".to_owned(),
            propagation_topology_fingerprint: "topology".to_owned(),
        };
        let mut runtime = NvidiaPrivateApiContract {
            state: NvidiaPrivateApiState::Verified,
            driver_version: Some("610.57.04".to_owned()),
            vbios_version: Some("98.02.2E.80.50".to_owned()),
            vbios_rom_sha256: Some("rom".to_owned()),
            nvidia_api_sha256: Some("api".to_owned()),
            gsp_firmware_sha256: Some("gsp".to_owned()),
            propagation_topology_fingerprint: Some("topology".to_owned()),
            ..Default::default()
        };
        assert!(binding.matches_runtime(&runtime));
        assert_eq!(
            BlackwellContractBinding::from_runtime(&runtime),
            Some(binding.clone())
        );
        runtime.state = NvidiaPrivateApiState::ReadOnlyQuarantined;
        assert!(!binding.matches_runtime(&runtime));
        assert_eq!(BlackwellContractBinding::from_runtime(&runtime), None);
        runtime.state = NvidiaPrivateApiState::Verified;
        runtime.vbios_rom_sha256 = Some("changed".to_owned());
        assert!(!binding.matches_runtime(&runtime));
        runtime.vbios_rom_sha256 = Some("rom".to_owned());
        runtime.propagation_topology_fingerprint = Some("changed-topology".to_owned());
        assert!(!binding.matches_runtime(&runtime));
    }

    #[test]
    fn blackwell_control_configuration_round_trips_without_folding_unknowns_into_zero() {
        let binding = BlackwellContractBinding {
            driver_version: "610.57.04".to_owned(),
            vbios_version: "98.02.2E.80.50".to_owned(),
            vbios_rom_sha256: "rom".to_owned(),
            nvidia_api_sha256: "api".to_owned(),
            gsp_firmware_sha256: "gsp".to_owned(),
            propagation_topology_fingerprint: "topology".to_owned(),
        };
        let mut blackwell = BlackwellControlConfiguration {
            contract_binding: binding,
            allow_unverified_propagation_control: true,
            ..Default::default()
        };
        let xbar = blackwell
            .domains
            .entry(NvidiaClockDomain::Xbar)
            .or_default();
        xbar.frequency_offset_khz = Some(52_500);
        xbar.point_offsets_khz.insert(17, -7_500);
        // Deliberately keep the unverified rail value unavailable.
        assert_eq!(xbar.msvdd_offset_uv, None);

        let mut gpu = GpuConfig::default();
        gpu.clocks_configuration.blackwell_control = Some(blackwell);
        let serialized = serde_json::to_string(&gpu).unwrap();
        let restored: GpuConfig = serde_json::from_str(&serialized).unwrap();

        assert_eq!(restored, gpu);
        assert!(!serialized.contains("msvdd_offset_uv"));
        assert!(serialized.contains("allow_unverified_propagation_control"));
    }
}
