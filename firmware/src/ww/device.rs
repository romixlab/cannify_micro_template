//! `device`: the device contract (`cannify_micro_api::Device`), and the values of its `const` items.

use super::Context;
use super::ServerState;
use cannify_micro_api::{CanBitRate, CanIdPolicy, SiliconRevision, Variant};
use cnt::cnt;
use core::sync::atomic::AtomicU32;
use embassy_stm32::pac;
use wire_weaver::prelude::*;
use ww_board_info::{BoardSummary, RevisionSource};
use ww_counters::{BufferInfo, CounterBuffer, CountersInfo, Index, Word, read_words, reset_words};
use ww_device::ww_link::can::CanNodeId;
#[cfg(not(feature = "swap"))]
use ww_dfu::{BootState, NodeInfo};
use ww_dfu::{BootTarget, Error as DfuError};
use ww_error::CommonError;
use ww_firmware_info::{BUILD_ID_MAX_LEN, FirmwareSummary, ResetRecord};
use ww_log::DefmtInfo;
use ww_pin_diag::Point;
use ww_settings::shrink_wrap::ArrayString;
use ww_uid::UniqueId;
use ww_user_info::{MAX_NAME_LEN, NameMax, NotesMax, UserInfoCaps, UserInfoError};

/// Product name of `device.board` and `device.dfu.node`.
const PRODUCT: &str = "B129A CANnify Micro HV Pico-Lock";

// ww_firmware_info::LastReset at device.last_reset: why the device last reset, and the crash record after a fault or
// panic.
impl ServerState {
    pub(super) fn device_last_reset_last_reset(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<ResetRecord<'_>> {
        Ready(crate::last_reset::record(&self.last_reset))
    }

    pub(super) fn device_last_reset_boot_count(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<ww_firmware_info::Count<ww_firmware_info::Boot, u32>> {
        Ready(self.last_reset.boot_count().into())
    }

    pub(super) fn device_last_reset_clear(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<()> {
        bedrock_crash::clear(&mut self.last_reset);
        Ready(())
    }
}

// ww_user_info::UserInfo at device.label: the name a user gives this unit. A write is in flash before the call
// answers, and the flash is written only when the name changed. The USB interface
// string (`start` in ww.rs) has it from the next boot on.
impl ServerState {
    pub(super) async fn set_device_label_name(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: MaxLen<&'_ str, { MAX_NAME_LEN.get() as usize }>,
    ) -> SetResult<Error<'_, UserInfoError>> {
        let Ok(label) = ArrayString::try_from(*value) else {
            return SetError(Error::Api(UserInfoError::TooLong { max: MAX_NAME_LEN }));
        };
        self.settings.set(|s| s.label = label);
        match self.persist_settings().await {
            Ok(()) => Set,
            Err(e) => SetError(Error::Common(e)),
        }
    }

    pub(super) async fn get_device_label_name(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<MaxLen<&'_ str, { MAX_NAME_LEN.get() as usize }>, Error<'_, UserInfoError>> {
        Value(MaxLen::new_unchecked(self.settings.get().label.as_str()))
    }
}

// ww_counters::Counters at device.counters: the cnt counters in RAM and in the backup registers.
impl ServerState {
    pub(super) fn device_counters_read(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        buffer: CounterBuffer,
        offset: Index<Word, u16>,
    ) -> RpcResult<Result<MaxLen<RefVec<'_, UVlq32>, { ww_counters::MAX_WORDS }>, CommonError<'_>>>
    {
        let (words, used) = counter_buffer(buffer);
        Ready(read_words(
            words,
            used,
            offset.get(),
            &mut self.counters_page,
        ))
    }

    pub(super) fn device_counters_reset(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        buffer: CounterBuffer,
    ) -> RpcResult<Result<(), CommonError<'_>>> {
        reset_words(counter_buffer(buffer).0);
        Ready(Ok(()))
    }
}

/// A `cnt` buffer and its used words.
fn counter_buffer(buffer: CounterBuffer) -> (&'static [AtomicU32], usize) {
    match buffer {
        CounterBuffer::Ram => (cnt::counters_ram_buffer(), cnt::ram_used_words()),
        CounterBuffer::Backup => (cnt::counters_bkp_buffer(), cnt::bkp_used_words()),
    }
}

// ww_log::LogDefmt at device.log: the defmt log (src/log.rs). Its session starts at boot, so a host that resumes it
// gets the log from before it connected (and from before a crash); opening it anew drops what is kept. The log is
// sent over USB only (`server_task` in ww.rs): an open over CAN is refused. A resume or a close over CAN still reaches
// the one stream state; wire_weaver SRV-104 events-routed-by-owner gives each session its own.
impl ServerState {
    pub(super) fn device_log_frames(
        &mut self,
        cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<Result<(), CommonError<'_>>> {
        if cx.medium() == super::Medium::Can {
            cnt!(log_open_refused: u32);
            return Ready(Err(CommonError::WrongState {
                reason: Detail::text("the log is sent over USB only"),
            }));
        }
        Ready(Ok(()))
    }

    pub(super) fn close_device_log_frames(&mut self, _cx: &mut Context<'_, impl EventOut>) {}

    pub(super) fn stream_device_log_frames(&mut self) -> &mut crate::log::Stream {
        &mut self.log_frames
    }
}

// device.variant: the chip, read from the chip itself.
impl ServerState {
    pub(super) fn get_device_variant(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<Variant, CommonError<'_>> {
        Value(variant())
    }
}

/// DBGMCU_IDCODE and the FLASH_SIZE word (RM0444 40.4.1, 1.5).
fn variant() -> Variant {
    // the DBGMCU registers need their APB clock (RCC_APBENR1.DBGEN)
    pac::RCC.apbenr1().modify(|w| w.set_dbgen(true));
    let idcode = pac::DBGMCU.idcode().read();
    const FLASH_SIZE: *const u16 = 0x1FFF_75E0 as *const u16;
    // SAFETY: the engineering bytes, readable at any time
    let flash_kib = unsafe { FLASH_SIZE.read_volatile() };
    Variant {
        // DEV_ID is bits 11:0; the PAC's field also takes the reserved 15:12, which read 0x6 on a G0B1
        dev_id: idcode.dev_id() & 0xFFF,
        rev_id: idcode.rev_id(),
        revision: SiliconRevision::from_rev_id(idcode.rev_id()),
        flash_kib,
    }
}

// cannify_micro_api::Settings at device.settings: kept in flash, a write is there before the call answers.
impl ServerState {
    pub(super) async fn set_device_settings_led_at_boot(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: bool,
    ) -> SetResult<CommonError<'_>> {
        self.settings.set(|s| s.led_at_boot = value);
        match self.persist_settings().await {
            Ok(()) => Set,
            Err(e) => SetError(e),
        }
    }

    pub(super) async fn get_device_settings_led_at_boot(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<bool, CommonError<'_>> {
        Value(self.settings.get().led_at_boot)
    }

    /// A node id out of 1..=63 is refused; the CAN link takes a new one at the next boot. A person set it from now on.
    pub(super) async fn set_device_settings_can_node_id(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: u8,
    ) -> SetResult<CommonError<'_>> {
        if CanNodeId::new(value).is_none() {
            cnt!(can_node_id_refused: u32);
            return SetError(CommonError::InvalidArgument {
                arg: 0.into(),
                reason: Detail::text("a CAN node id is 1 to 63"),
            });
        }
        self.settings.set(|s| {
            s.can_node_id = value;
            s.can_node_id_allocated = false;
        });
        match self.persist_settings().await {
            Ok(()) => Set,
            Err(e) => SetError(e),
        }
    }

    pub(super) async fn get_device_settings_can_node_id(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<u8, CommonError<'_>> {
        Value(self.settings.get().can_node_id)
    }

    /// A rate this firmware doesn't know is refused; the CAN link takes a new one at the next boot.
    pub(super) async fn set_device_settings_can_bit_rate(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: CanBitRate,
    ) -> SetResult<CommonError<'_>> {
        if cannify_micro_board::can::bit_timing(value).is_none() {
            cnt!(can_bit_rate_refused: u32);
            return SetError(CommonError::InvalidArgument {
                arg: 0.into(),
                reason: Detail::text("a bit rate this firmware doesn't know"),
            });
        }
        self.settings.set(|s| s.can_bit_rate = value);
        match self.persist_settings().await {
            Ok(()) => Set,
            Err(e) => SetError(e),
        }
    }

    pub(super) async fn get_device_settings_can_bit_rate(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<CanBitRate, CommonError<'_>> {
        Value(self.settings.get().can_bit_rate)
    }

    /// A policy this firmware doesn't know is refused; the CAN link takes a new one at the next boot.
    pub(super) async fn set_device_settings_can_id_policy(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        value: CanIdPolicy,
    ) -> SetResult<CommonError<'_>> {
        if matches!(value, CanIdPolicy::Newer(_)) {
            cnt!(can_id_policy_refused: u32);
            return SetError(CommonError::InvalidArgument {
                arg: 0.into(),
                reason: Detail::text("a policy this firmware doesn't know"),
            });
        }
        self.settings.set(|s| s.can_id_policy = value);
        match self.persist_settings().await {
            Ok(()) => Set,
            Err(e) => SetError(e),
        }
    }

    pub(super) async fn get_device_settings_can_id_policy(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> GetResult<CanIdPolicy, CommonError<'_>> {
        Value(self.settings.get().can_id_policy)
    }

    pub(super) async fn device_settings_reset(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<Result<(), CommonError<'_>>> {
        self.settings.reset_to_defaults();
        Ready(self.persist_settings().await)
    }

    /// Writes the settings before answering, so `Ok` means they survive a power cut.
    async fn persist_settings(&mut self) -> Result<(), CommonError<'static>> {
        self.settings.persist().await.map_err(|_e| {
            defmt::error!("settings not saved: {}", _e);
            CommonError::Fault { code: 1 }
        })
    }
}

// ww_dfu::BootControl at device.boot and ww_dfu::UpdateNode at device.dfu.node: the firmware in place, updated by
// the STM32 ROM bootloader (src/boot.rs), or by the CAN bootloader (src/boot_behind.rs). With two slots: ww/dfu.rs.
#[cfg(not(feature = "swap"))]
impl ServerState {
    pub(super) fn device_boot_boot_state(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<BootState> {
        Ready(bedrock_rom_boot::dfu::boot_state())
    }

    pub(super) fn device_boot_confirm(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<Result<(), Error<'_, DfuError>>> {
        Ready(bedrock_rom_boot::dfu::confirm().map_err(Error::Api))
    }

    pub(super) fn device_boot_revert(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<Result<(), Error<'_, DfuError>>> {
        Ready(bedrock_rom_boot::dfu::revert().map_err(Error::Api))
    }

    pub(super) fn device_dfu_node_node(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<NodeInfo<'_>> {
        #[cfg(not(feature = "bootloader"))]
        let node = bedrock_rom_boot::dfu::node(PRODUCT, bedrock_rom_boot::fell_back());
        #[cfg(feature = "bootloader")]
        let node = crate::boot::node(PRODUCT);
        Ready(node)
    }
}

impl ServerState {
    /// The reply goes out first, then every session is closed and the chip resets (src/reboot.rs).
    ///
    /// Behind the CAN bootloader, `Updater` asked over CAN is that bootloader and asked over USB the STM32 ROM
    /// bootloader (src/boot_behind.rs). A flash through the ROM bootloader at 0x08000000 replaces the CAN bootloader.
    pub(super) fn device_boot_reboot(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        into: BootTarget,
    ) -> RpcResult<Result<(), Error<'_, DfuError>>> {
        defmt::info!("reboot into {}", into);
        #[cfg(not(feature = "bootloader"))]
        crate::reboot::request(bedrock_rom_boot::dfu::reboot_target(into));
        #[cfg(feature = "bootloader")]
        crate::boot::request(_cx.medium(), into);
        Ready(Ok(()))
    }
}

// Values of the API's `const` items (device and leds), served without a handler and read once per connection by a
// host.
impl super::server_impl::CannifyMicroApiConsts for ServerState {
    // name, version, git commit, build time and profile, from build.rs (ww_firmware_info::build::emit())
    const DEVICE_FIRMWARE_FIRMWARE: FirmwareSummary<'static> =
        ww_firmware_info::firmware_summary!();

    // GNU build id, kept in flash by memory.x: a host finds this firmware's ELF by it
    fn device_firmware_build_id(
        &self,
    ) -> MaxLen<RefVec<'_, u8>, { BUILD_ID_MAX_LEN.get() as usize }> {
        MaxLen::new_unchecked(RefVec::new_bytes(ww_firmware_info::build_id()))
    }

    // the board revision is the one docs/board describes, the firmware cannot read it; the serial is the chip's
    // unique id
    fn device_board_board(&self) -> BoardSummary<'_> {
        BoardSummary {
            name: MaxLen::new_unchecked(PRODUCT),
            revision: MaxLen::new_unchecked("A"),
            revision_source: RevisionSource::Assumed,
            variant: MaxLen::new_unchecked(""),
            bom_variant: MaxLen::new_unchecked(""),
            serial: MaxLen::new_unchecked(embassy_stm32::uid::uid_hex()),
            build_date: None,
        }
    }

    fn device_uid_ids(&self) -> MaxLen<RefVec<'_, UniqueId<'_>>, 4> {
        MaxLen::new_unchecked(RefVec::Slice { slice: &self.uid })
    }

    // kept in the settings store, no room for notes (`omit` in ww.rs)
    const DEVICE_LABEL_CAPABILITIES: UserInfoCaps = UserInfoCaps {
        name_max: NameMax::bounded(MAX_NAME_LEN.get() as u8),
        notes_max: NotesMax::bounded(0),
        persistent: true,
    };

    fn device_counters_info(&self) -> CountersInfo<'_> {
        let bkp = cnt::counters_bkp_buffer();
        CountersInfo {
            format: cnt::SIGNATURE_VERSION,
            ram: BufferInfo::new(cnt::ram_used_words(), cnt::counters_ram_buffer()),
            backup: (!bkp.is_empty()).then(|| BufferInfo::new(cnt::bkp_used_words(), bkp)),
            build_id: MaxLen::new_unchecked(RefVec::new_bytes(ww_firmware_info::build_id())),
        }
    }

    // the encoding defmt is built with, found at run time; a host decodes the frames with the ELF of this build id
    fn device_log_defmt(&self) -> DefmtInfo<'_> {
        DefmtInfo {
            encoding: crate::log::encoding(),
            build_id: MaxLen::new_unchecked(RefVec::new_bytes(ww_firmware_info::build_id())),
        }
    }

    // `pins` (beside the device contract, ww.rs): the free pins, from the table in src/pins.rs
    fn pins_points(&self) -> RefVec<'_, Point<'_>> {
        RefVec::Slice {
            slice: crate::pins::POINTS,
        }
    }

    // ww_indication::Indication at leds: its one LED (src/ww/leds.rs)
    const LEDS_NAMES: RefVec<'static, &'static str> = super::leds::NAMES;
}
