# Experimental Blackwell multi-domain V/F editor

> [!CAUTION]
> This alternative implementation and most of its documentation were generated
> by OpenAI Codex under Loong0x00's direction, then built and tested on real
> hardware. It has not been reviewed or endorsed by the LACT maintainers. Treat
> it as experimental research code, not as a stable NVIDIA private-API contract.

This branch explores a different UI and state model from the clock-domain
sliders in upstream PR #1158. It presents the three native XBAR, SYS and NVD
V/F mappings as independently visible curves over their shared physical MSVDD
rail. A linked MSVDD control is only a convenience action that changes three
native per-domain mapping offsets; it is not represented as a fourth native
control or as one XBAR-only voltage offset.

The implementation also keeps the following layers separate:

- each domain's 127-point STATUS curve and its deeper source/base fields;
- domain-wide frequency offset, per-point frequency CONTROL and per-domain
  MSVDD mapping offset;
- the GPC-to-XBAR U16.16 propagation relation;
- literal RM `targetFreq` / `actualFreq` fields;
- the independent `CLK_MEASURE_FREQ` physical clock counter;
- a locally composed request and an explicitly non-readback constraint preview.

## Verification boundary

The current write contract is pinned to one tested stack:

- GPU: GeForce RTX 5090 / GB202;
- driver: `610.57.04`;
- VBIOS: `98.02.2E.80.50`;
- VBIOS ROM SHA-256:
  `f9a4bcf866c216f633ca322d14ff9de02e8238aeee93ebe7de0a20ab9c5f77cf`;
- NVIDIA API SHA-256:
  `fea6a0090bbdca9b294682b34a8808e1a4e3f6613f9b6684b412893d5047cef8`;
- GSP firmware SHA-256:
  `c0156954f3e048d56011524e0c2ae2881bb6db8173b53f9b2f4eb94197f02999`;
- propagation-topology fingerprint:
  `f96326f3caaa82599f9a927f692866a5927f1fc9c322f7ce497d7bb7fc8871d7`.

Driver, VBIOS ROM, NVIDIA API, GSP firmware or propagation-topology changes
invalidate the experimental write contract. The configuration is not
automatically applied across such a change.

### Confirmed on this exact contract

- XBAR, SYS and NVD have independently readable 127-point banks on one shared
  MSVDD voltage grid.
- XBAR/SYS domain offsets, XBAR/SYS point offsets and all three native MSVDD
  mapping offsets can be adopted, read back and restored through complete
  control-block transactions.
- The tested MSVDD mapping envelope is `-50..+50 mV`. This is an
  adoption/restore envelope, not a vendor safe range or a stability claim.
- XBAR/SYS point CONTROL accepted and restored requests through at least
  `-1000..+1000 MHz` at the probed point. STATUS showed monotonic flattening and
  backward propagation rather than independent linear points.
- The active GPC-to-XBAR relation CONTROL can be written, read back and restored
  in the tested raw U16.16 envelope.
- Fresh direct `CLK_MEASURE_FREQ` reads are distinct from the private RM
  `actualFreq` and `targetFreq` fields. In particular, `actualFreq` can lag the
  direct counter during idle gating.

### Deliberately not claimed

- The tested offset envelopes are not long-term stability qualifications.
- A successful relation SET/readback does not prove that propagation is the
  binding XBAR constraint for every workload.
- RM `targetFreq` or `actualFreq` is not renamed to final grant, winner or
  physical frequency.
- The aggregate MSVDD target does not identify the winning voltage-request
  client and is not a physical sense reading.
- NVD per-point writes are not enabled: fresh CONTROL/STATUS discarded both
  tested directions after initially accepting the SET.
- No result is generalized to a different driver, firmware, topology or GPU.

## Safety model

Every production private write starts from fresh INFO/STATUS/CONTROL data,
checks the complete contract identity, saves complete preimages, changes only
the selected fields, requires exact full-object readback and restores the
preimages in reverse order on failure. Experimental NVD-domain and propagation
writes require separate explicit opt-ins.

The GUI labels raw RM fields literally and keeps requested CONTROL, observed
STATUS, constraint preview and direct physical measurement visually distinct.

## Build and tests

```sh
cargo fmt --all --check
cargo test -p lact-schema
cargo test -p lact-gui msvdd_curve --lib
cargo test -p lact-daemon blackwell_vf
cargo clippy -p lact-gui -p lact-schema --all-targets -- -D warnings
cargo build --release --bin lact
```

The ignored live SET tests remain gated by explicit environment variables and
receipt directories. Ordinary unit tests do not issue private hardware writes.

The more detailed implementation and experiment ledger is in
[BLACKWELL_MULTI_DOMAIN_VF_DEVELOPMENT_GUIDE.md](BLACKWELL_MULTI_DOMAIN_VF_DEVELOPMENT_GUIDE.md).
