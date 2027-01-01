# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.5.12] - 2027-01-01

### Added

- The swap bootloader stores why it did not start the application; `cannify last-reset` and a probe show it (FW-105).

### Changed

- The firmware has 3 words for backup counters instead of 4; the fourth register holds the bootloader's reason (FW-105).

### Fixed

- The swap bootloader goes to the ROM bootloader only after three failed checks in a row, not one (FW-105).

## [0.5.11] - 2027-01-01

### Added

- Swap bootloader in `swap_bootloader/`: two slots, an image on trial, the old one back unless it confirms (FW-105).
- Feature `swap`: the running firmware receives its update over CAN or USB; `just swap-image`, `just flash-all-swap` (FW-106).
- API 0.3.7: `device.dfu` serves `inventory`, `stage` and `bulk` in a firmware with two slots (API-86).

### Changed

- The firmware closes its USB and CAN sessions before a requested reboot, so the host reconnects at once (FW-104).

### Fixed

- A settings write waits until flash bank 2 has finished, not only bank 1 (FW-103).
- The firmware and its images carry the version of the release; all of them said 0.1.0 (FW-104, FW-106).

## [0.5.10] - 2027-01-01

### Added

- CAN bootloader in `bootloader/`: verifies the application at every start and installs unsigned firmware over the bus (FW-103).
- The bootloader takes 62 KB at most, checked by `just lint`; `just test-bootloader` checks its assembly routines (FW-103).
- Feature `bootloader` links the firmware behind the CAN bootloader; `just app-image`, `just flash-all` (FW-104).
- `cannify_micro_boot_api`: the API of the bootloader, the update traits of `ww_dfu` (API-85).

### Changed

- Takes wire_weaver 0.33.3, canzone 0.7.0 and chunky 0.13.0, each from its main branch.

## [0.5.9] - 2027-01-01

### Changed

- Built on wire_weaver 0.33.0, ww_stdlib 0.36.0 and canzone 0.6.12.
- A bit rate set for this node alone goes back after 4 s unless the host confirms it.
- One stray message from the node's own id no longer takes the id away; `bus_own_id_heard` counts them.

## [0.5.8] - 2026-12-31

### Changed

- Built on wire_weaver 0.31.0 and ww_stdlib 0.34.0.

## [0.5.7] - 2026-12-31

### Changed

- The CAN controller takes only frames to the node, all nodes and its group `lamps`, not to other groups.
- Built on wire_weaver 0.30.0, ww_stdlib 0.32.0 and canzone 0.6.11.

## [0.5.6] - 2026-12-29

### Changed

- Built on wire_weaver 0.28.1 and canzone 0.6.8: the CAN driver blocks interrupts for a shorter time.
- Messages of several CAN frames cost less CPU time: their CRC uses a table, for 1 KB of flash.

## [0.5.5] - 2026-12-29

### Changed

- Built on wire_weaver 0.28.0, ww_stdlib 0.30.0 and canzone 0.6.7. The APIs 0.3.5 and bus 0.1.2 stay compatible.

## [0.5.4] - 2026-12-25

### Fixed

- Over CAN, the board no longer drops the first request of about 1 in 64 new connections (wire_weaver 0.22.3).

## [0.5.3] - 2026-12-25

### Fixed

- After a CAN bus fault the board waits 10 to 200 ms before it returns, and no longer disturbs a faulty bus constantly.

### Changed

- The CAN controller runs at 40 MHz instead of 12 MHz, fast enough for CAN FD at 5 Mbit/s.

## [0.5.2] - 2026-12-25

### Fixed

- Over CAN, the board no longer loses requests that arrive while it sends an answer.

### Changed

- Takes wire_weaver 0.22.0 and ww_stdlib 0.24.0; `can.rs` declares the queue of received CAN frames.

## [0.5.1] - 2026-12-25

### Changed

- Takes wire_weaver 0.21.0 and ww_stdlib 0.23.0; the bus's time master is now called time leader.

## [0.5.0] - 2026-12-24

### Changed

- **Breaking:** takes wire_weaver 0.20.0: a `ww` or program built with 0.19 no longer connects; update both.

## [0.4.2] - 2026-12-23

### Changed

- Takes wire_weaver 0.19.0 and canzone 0.5.0; `cannify_micro_api` 0.3.4 and `cannify_micro_bus_api` 0.1.1, same bytes on the wire.

## [0.4.1] - 2026-12-23

### Fixed

- The dev firmware builds for size: at `opt-level = 3` its code outgrew flash bank 1 (FW-102).

## [0.4.0] - 2026-12-23

### Added

- A fixed node id never moves: with another board on it, this one is silent, D14 blinks fast (FW-101).
- `device.settings.can_id_policy` makes the node id fixed or movable; `cannify_micro_api` 0.3.3, wire `w1.2` (API-84).
- The board follows the CAN bus's shared time, or gives it to the others (FW-102).

### Changed

- The CAN driver is taken under its new name, `canzone` (FW-102).
- A bit rate of the whole bus is on trial until every board is at it, and only then stored (FW-101).
- WireWeaver 0.18.0, ww_stdlib 0.19.0 and embedded_bedrock 0.14.0 (FW-102).
- `cannify` and the Python module read the clock's rate in ppb (FW-102).

### Fixed

- A node id or bit rate from the bus is stored at once, so a reset right after it keeps it (FW-101).
- `just setup` installs probe-rs when it is started from PowerShell 7 on Windows (TPL-8).

## [0.3.0] - 2026-12-21

### Added

- The firmware serves its API over CAN too, node 16 at 1 Mbit/s by default (FW-12).
- `device.settings.can_node_id` and `can_bit_rate`, on wire `w1.1` (API-5).
- The board is a Chorus node with discovery; one bus write to `lamps` sets every board's LED (FW-13).
- The bus API crate `cannify_micro_bus_api` and the guide `docs/add-your-own-function.md` (API-6).

### Changed

- WireWeaver 0.15.0, ww_stdlib 0.16.0, embedded_bedrock 0.12.0; the API names each item's effect.

## [0.2.0] - 2026-11-18

### Changed

- **Breaking:** WireWeaver crates come from their new repositories: `wire_weaver` (framework), `ww_base` (`ww_si`, `ww_date_time`, `ww_error`), `ww_stdlib` (standard APIs); `ww` installs from `ww_tools`.
- **Breaking:** `cannify_micro_api` 0.3.0 on wire line `w1.0`: takes `ww_api`; `Settings` answers common errors only; the standard APIs' typed numbers.
- API snapshots in WireWeaver's model format 0.4.0 (EVO-82); older versions converted, the current one saved again.
- `cannify dfu` shows the update node's app image and security floor instead of the app version.

## [0.1.1] - 2026-11-07

- docs: internal references removed

## [0.1.0] - 2026-11-03

### Added

- First version: firmware for the CANnify Micro generated by embedded_bedrock's firmware template (embassy, defmt,
  WireWeaver over USB, settings store with the board's label, `cnt` counters with backup registers, crash capture,
  `pins` (`ww_pin_diag::PinDiag`, `just pins`)), the `cannify_micro_api` API crate, the `cannify_micro_client`
  library, the `cannify` command line with live shell completion, the `cannify_micro` Python module, `just` recipes,
  CI, the API evolution check and `just rename`.

### Changed

- `device.board.set_reworks` (`ww_board_info` 0.3.0, STD-98) added to `omit` next to `device.board.REWORKS` in
  `firmware/src/ww.rs`: reworks aren't served; keeps building once STD-98 lands on wire_weaver main.
- `cannify_micro_api` bumped 0.1.0 → 0.2.0: wire_weaver STD-98 changed the wire signature of several `ww_stdlib`
  traits the API uses, a breaking change the evolution check caught; new snapshot at
  `cannify_micro_api/api_snapshots/cannify_micro_api_0_2_0.ron`.
