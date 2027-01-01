//! The handlers of `cannify_micro_boot_api`: `ww_dfu` answered by chunky's update node on the application's slot.
//!
//! The handlers are not async and the flash is written in them: a host has one step in flight, and the others wait in
//! the receive queue.

use cannify_micro_board::flash::{ChipFlash, Watched};
use chunky::Part;
use chunky::in_place::InPlaceUpdater;
use chunky_ww::ChunkyNode;
use wire_weaver::prelude::*;
use wire_weaver::{BlockingEventQueue, CallContext, WireWeaverApiBackend};
use ww_client_server::StreamSideband;
use ww_device::LinkConfig;
use ww_dfu::{
    AckEvery, BootState, BootTarget, ChunkState, Error, MAX_CHUNKS_PAGE, MAX_HEADER_LEN,
    MAX_PIECE_LEN, NodeInfo, PlanSegment, Progress, Session, Slot, SlotLayout, StageLimits, Target,
};
use ww_si::units::{Block, Byte, Chunk, Step};
use ww_si::{Bytes, Count, Index};
use ww_stream::sink::SinkCredit;

use crate::layout::SlotAndRecord;

/// A partition of the flash `F`.
pub(crate) type Partition<F> = Part<'static, F>;
/// chunky's node on one slot, which it only reads as the active one.
pub(crate) type UpdateNode<F> =
    ChunkyNode<'static, Partition<F>, Partition<F>, InPlaceUpdater<Partition<F>>>;
/// The flash of this program.
pub(crate) type Flash = Watched<ww_ecc_flash::EccStrictFlash<ChipFlash<SlotAndRecord>>>;

/// What a host asked for that ends this run of the bootloader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    /// The image is installed and verified: start it, unless the host says so first.
    Installed,
    /// `reboot(App)`.
    Application,
    /// `reboot(Updater)`.
    Updater,
}

/// The API's state.
pub(crate) struct Update {
    node: UpdateNode<Flash>,
    /// One page of `Inventory::chunks`.
    page: [ChunkState; MAX_CHUNKS_PAGE],
    /// Receive buffer of the `plan` sink.
    plan_credit: SinkCredit,
    leave: Option<Leave>,
}

/// Room for two of the largest segments.
fn plan_credit() -> SinkCredit {
    let item_max = server_impl::stream_data_ser().bulk().plan_max_item_bytes();
    let room = 2 * item_max.expect("a segment's data has a largest length");
    SinkCredit::sized_for(room, item_max)
}

type Reply<'i, T> = RpcResult<Result<T, wire_weaver::Error<'i, Error>>>;

impl Update {
    pub(crate) fn new(node: UpdateNode<Flash>) -> Self {
        Self {
            node,
            page: [ChunkState::Blank; MAX_CHUNKS_PAGE],
            plan_credit: plan_credit(),
            leave: None,
        }
    }

    /// Sends the node's queued events on `Stage::event`.
    fn send_events(&mut self, cx: &mut Context<'_, impl BlockingEventOut>) {
        while let Some(event) = self.node.next_event() {
            // an event is news only: the host asks `progress` when one is lost
            let _ = server_impl::stream_data_ser()
                .stage()
                .event_send_blocking(&event, cx);
        }
    }
}

// ww_dfu::UpdateNode, BootControl and Inventory
impl Update {
    fn node_node(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
    ) -> RpcResult<NodeInfo<'_>> {
        Ready(self.node.node())
    }

    fn boot_boot_state(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
    ) -> RpcResult<BootState> {
        // in place it is a value in RAM; without one there is no image that could start
        Ready(self.node.boot_state().unwrap_or(BootState::Updating))
    }

    fn boot_confirm(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) -> Reply<'_, ()> {
        Ready(self.node.confirm().map_err(Into::into))
    }

    fn boot_revert(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) -> Reply<'_, ()> {
        Ready(self.node.revert().map_err(Into::into))
    }

    fn boot_reboot(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        into: BootTarget,
    ) -> Reply<'_, ()> {
        self.leave = Some(match into {
            BootTarget::App => Leave::Application,
            BootTarget::Updater => Leave::Updater,
        });
        Ready(Ok(()))
    }

    fn inventory_layout(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        slot: Slot,
    ) -> Reply<'_, SlotLayout> {
        Ready(self.node.layout(slot).map_err(Into::into))
    }

    fn inventory_manifest_digest(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        slot: Slot,
    ) -> Reply<'_, [u8; 8]> {
        Ready(self.node.manifest_digest(slot).map_err(Into::into))
    }

    fn inventory_chunks(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        slot: Slot,
        first: Index<Chunk, u16>,
        count: Count<Chunk, u16>,
    ) -> Reply<'_, MaxLen<RefVec<'_, ChunkState>, { MAX_CHUNKS_PAGE }>> {
        let read = self
            .node
            .chunks(slot, first.get(), count.get(), &mut self.page);
        Ready(match read {
            Ok(n) => {
                let slice = self.page.get(..n).unwrap_or(&self.page);
                // the page has MAX_CHUNKS_PAGE entries, so `slice` is never longer
                Ok(MaxLen::new_unchecked(RefVec::Slice { slice }))
            }
            Err(e) => Err(e.into()),
        })
    }
}

// ww_dfu::Stage
impl Update {
    fn stage_limits(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
    ) -> RpcResult<StageLimits> {
        Ready(self.node.limits())
    }

    fn stage_begin(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        target: Target,
        header: MaxLen<RefVec<'_, u8>, { MAX_HEADER_LEN.get() as usize }>,
    ) -> Reply<'_, Session> {
        Ready(
            self.node
                .begin(target, header.as_slice())
                .map_err(Into::into),
        )
    }

    fn stage_erase(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        index: Index<Step, u32>,
        block: Index<Block, u16>,
    ) -> Reply<'_, ()> {
        Ready(
            self.node
                .erase(index.get(), block.get())
                .map_err(Into::into),
        )
    }

    fn stage_copy(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        index: Index<Step, u32>,
        dst: Index<Chunk, u16>,
        src: Index<Chunk, u16>,
        hash: [u8; 8],
    ) -> Reply<'_, ()> {
        let copied = self.node.copy(index.get(), dst.get(), src.get(), hash);
        Ready(copied.map_err(Into::into))
    }

    fn stage_write(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        index: Index<Step, u32>,
        dst: Index<Chunk, u16>,
        hash: [u8; 8],
        offset: Index<Byte, u32>,
        data: MaxLen<RefVec<'_, u8>, { MAX_PIECE_LEN.get() as usize }>,
    ) -> Reply<'_, ()> {
        let written = self
            .node
            .write(index.get(), dst.get(), hash, offset.get(), data.as_slice());
        Ready(written.map_err(Into::into))
    }

    fn stage_progress(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
    ) -> Reply<'_, Progress> {
        Ready(self.node.progress().map_err(Into::into))
    }

    /// Verifies the whole slot. Its answer goes out before the board leaves for the application.
    fn stage_finish(
        &mut self,
        cx: &mut Context<'_, impl BlockingEventOut>,
    ) -> Reply<'_, BootState> {
        let finished = self.node.finish();
        self.send_events(cx);
        if finished == Ok(BootState::Confirmed) {
            self.leave = Some(Leave::Installed);
        }
        Ready(finished.map_err(Into::into))
    }

    fn stage_abort(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) -> RpcResult<()> {
        self.node.abort();
        Ready(())
    }

    fn stage_event(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) -> RpcResult<()> {
        Ready(())
    }

    fn close_stage_event(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) {}

    fn sideband_stage_event(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }
}

// ww_dfu::StageBulk
impl Update {
    fn bulk_begin_bulk(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        target: Target,
        header: MaxLen<RefVec<'_, u8>, { MAX_HEADER_LEN.get() as usize }>,
        total_len: Bytes<u32>,
        ack_every: AckEvery,
    ) -> Reply<'_, Session> {
        let every = ack_every.value().map_or(0, |bytes| bytes.get());
        let begun = self
            .node
            .begin_bulk(target, header.as_slice(), total_len.get(), every);
        Ready(begun.map_err(Into::into))
    }

    fn credit_bulk_plan(&mut self) -> &mut SinkCredit {
        &mut self.plan_credit
    }

    fn sideband_bulk_plan(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }

    fn write_bulk_plan(
        &mut self,
        cx: &mut Context<'_, impl BlockingEventOut>,
        value: PlanSegment<'_>,
    ) {
        let ack = self.node.segment(value.offset.get(), value.data.as_slice());
        // the segment is consumed: its bytes are free again
        self.plan_credit.free(self.plan_credit.last_item_len());
        if let Some(ack) = ack {
            // the host asks for the state again when an acknowledgement is lost
            let _ = server_impl::stream_data_ser()
                .bulk()
                .plan_ack_send_blocking(&ack, cx);
        }
        self.send_events(cx);
    }

    fn bulk_plan_ack(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) -> RpcResult<()> {
        Ready(())
    }

    fn close_bulk_plan_ack(&mut self, _cx: &mut Context<'_, impl BlockingEventOut>) {}

    fn sideband_bulk_plan_ack(
        &mut self,
        _cx: &mut Context<'_, impl BlockingEventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }
}

mod server_impl {
    wire_weaver::ww_codegen!(
        cannify_micro_boot_api :: CannifyMicroBoot for super::Update,
        server = true, no_alloc = true, use_async = false,
        method_model = "_=immediate",
        property_model = "_=get_set",
    );
}

/// What answers the requests of a session.
#[expect(
    clippy::large_enum_variant,
    reason = "there is one value of it, and no heap to put the large one on"
)]
pub(crate) enum Backend {
    /// Nothing does, in the short time the bootloader listens for a call. A session that opens ends that time, so its
    /// requests meet the other one.
    Listening,
    Updating(Update),
}

impl Backend {
    /// What a host asked for since the last call.
    pub(crate) fn take_leave(&mut self) -> Option<Leave> {
        match self {
            Backend::Listening => None,
            Backend::Updating(update) => update.leave.take(),
        }
    }
}

impl WireWeaverApiBackend for Backend {
    type Medium = ();

    fn process_bytes<'a>(
        &mut self,
        origin: &CallContext,
        out: &mut BlockingEventQueue<'_>,
        medium: (),
        data: &[u8],
        scratch: &'a mut [u8],
    ) -> Result<&'a [u8], shrink_wrap::Error> {
        match self {
            Backend::Listening => Ok(&[]),
            Backend::Updating(update) => {
                update.process_request_from(origin, data, scratch, out, medium)
            }
        }
    }

    fn version(&self) -> FullVersion<'_> {
        cannify_micro_boot_api::CANNIFY_MICRO_BOOT_FULL_GID
    }
}

/// The API's hash without doc strings, which the node tells in discovery.
pub(crate) fn api_hash() -> &'static [u8] {
    match server_impl::api_hash().no_docs.hash {
        RefVec::Slice { slice } => slice,
        RefVec::Buf { .. } => unreachable!("the generated hash is a constant"),
    }
}

/// What the server tells a host at the start of a session.
pub(crate) fn link_config() -> LinkConfig<'static> {
    LinkConfig::new(
        cannify_micro_boot_api::CANNIFY_MICRO_BOOT_FULL_GID,
        cannify_micro_boot_api::CANNIFY_MICRO_BOOT_WIRE_VERSION,
        server_impl::api_hash(),
        server_impl::image_facts(),
        ww_client_server::COMPACT_VERSION,
    )
}
