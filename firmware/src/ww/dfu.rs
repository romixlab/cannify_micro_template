//! `device.boot` and `device.dfu` with two slots (cargo feature `swap`): `ww_dfu` answered by chunky's node
//! (src/update.rs).
//!
//! The flash is written in the handlers. A host has one step in flight, and received frames wait in the queues of the
//! links meanwhile.

use super::{Context, ServerState, server_impl};
use cnt::cnt;
use wire_weaver::prelude::*;
use ww_client_server::StreamSideband;
use ww_dfu::{
    AckEvery, BootState, ChunkState, Error as DfuError, MAX_CHUNKS_PAGE, MAX_HEADER_LEN,
    MAX_PIECE_LEN, NodeInfo, PlanSegment, Progress, Session, Slot, SlotLayout, StageLimits, Target,
};
use ww_si::units::{Block, Byte, Chunk, Step};
use ww_si::{Bytes, Count, Index};
use ww_stream::sink::SinkCredit;

type Reply<'i, T> = RpcResult<Result<T, Error<'i, DfuError>>>;
type PlanHeader<'i> = MaxLen<RefVec<'i, u8>, { MAX_HEADER_LEN.get() as usize }>;

/// The longest item of the `plan` sink, a segment with its data.
pub fn plan_item_len_max() -> Option<u32> {
    server_impl::stream_data_ser()
        .device()
        .dfu()
        .bulk()
        .plan_max_item_bytes()
}

impl ServerState {
    /// Sends the node's queued events on `Stage::event`.
    async fn send_update_events(&mut self, cx: &mut Context<'_, impl EventOut>) {
        while let Some(event) = self.update.node.next_event() {
            let sent = server_impl::stream_data_ser()
                .device()
                .dfu()
                .stage()
                .event_send(&event, cx)
                .await;
            // an event is news only: the host asks `progress` when one is lost
            if sent.is_err() {
                cnt!(update_events_lost: u32);
            }
        }
    }
}

// ww_dfu::BootControl at device.boot (`reboot` is in device.rs) and ww_dfu::UpdateNode at device.dfu.node
impl ServerState {
    pub(super) fn device_boot_boot_state(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<BootState> {
        // the node keeps the state it read last, for a read that fails
        let state = self.update.node.boot_state();
        Ready(state.unwrap_or_else(|_| self.update.node.node().boot_state))
    }

    pub(super) fn device_boot_confirm(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> Reply<'_, ()> {
        Ready(self.update.node.confirm().map_err(Error::Api))
    }

    /// An image on trial is not confirmed any more: the next reset brings the one before it back.
    pub(super) fn device_boot_revert(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> Reply<'_, ()> {
        Ready(self.update.node.revert().map_err(Error::Api))
    }

    pub(super) fn device_dfu_node_node(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<NodeInfo<'_>> {
        Ready(self.update.node.node())
    }
}

// ww_dfu::Inventory at device.dfu.inventory
impl ServerState {
    pub(super) fn device_dfu_inventory_layout(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        slot: Slot,
    ) -> Reply<'_, SlotLayout> {
        Ready(self.update.node.layout(slot).map_err(Error::Api))
    }

    pub(super) fn device_dfu_inventory_manifest_digest(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        slot: Slot,
    ) -> Reply<'_, [u8; 8]> {
        Ready(self.update.node.manifest_digest(slot).map_err(Error::Api))
    }

    pub(super) fn device_dfu_inventory_chunks(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        slot: Slot,
        first: Index<Chunk, u16>,
        count: Count<Chunk, u16>,
    ) -> Reply<'_, MaxLen<RefVec<'_, ChunkState>, { MAX_CHUNKS_PAGE }>> {
        let update = &mut self.update;
        let read = update
            .node
            .chunks(slot, first.get(), count.get(), &mut update.page);
        Ready(match read {
            Ok(n) => {
                let slice = update.page.get(..n).unwrap_or(&update.page);
                // the page has MAX_CHUNKS_PAGE entries, so `slice` is never longer
                Ok(MaxLen::new_unchecked(RefVec::Slice { slice }))
            }
            Err(e) => Err(Error::Api(e)),
        })
    }
}

// ww_dfu::Stage at device.dfu.stage
impl ServerState {
    pub(super) fn device_dfu_stage_limits(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<StageLimits> {
        Ready(self.update.node.limits())
    }

    pub(super) fn device_dfu_stage_begin(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        target: Target,
        header: PlanHeader<'_>,
    ) -> Reply<'_, Session> {
        let begun = self.update.node.begin(target, header.as_slice());
        Ready(begun.map_err(Error::Api))
    }

    pub(super) fn device_dfu_stage_erase(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        index: Index<Step, u32>,
        block: Index<Block, u16>,
    ) -> Reply<'_, ()> {
        let erased = self.update.node.erase(index.get(), block.get());
        Ready(erased.map_err(Error::Api))
    }

    pub(super) fn device_dfu_stage_copy(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        index: Index<Step, u32>,
        dst: Index<Chunk, u16>,
        src: Index<Chunk, u16>,
        hash: [u8; 8],
    ) -> Reply<'_, ()> {
        let node = &mut self.update.node;
        let copied = node.copy(index.get(), dst.get(), src.get(), hash);
        Ready(copied.map_err(Error::Api))
    }

    pub(super) fn device_dfu_stage_write(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        index: Index<Step, u32>,
        dst: Index<Chunk, u16>,
        hash: [u8; 8],
        offset: Index<Byte, u32>,
        data: MaxLen<RefVec<'_, u8>, { MAX_PIECE_LEN.get() as usize }>,
    ) -> Reply<'_, ()> {
        let node = &mut self.update.node;
        let written = node.write(index.get(), dst.get(), hash, offset.get(), data.as_slice());
        Ready(written.map_err(Error::Api))
    }

    pub(super) fn device_dfu_stage_progress(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> Reply<'_, Progress> {
        Ready(self.update.node.progress().map_err(Error::Api))
    }

    /// Verifies the whole second slot and arms the swap. The host asks for the reboot.
    pub(super) async fn device_dfu_stage_finish(
        &mut self,
        cx: &mut Context<'_, impl EventOut>,
    ) -> Reply<'_, BootState> {
        let finished = self.update.node.finish();
        self.send_update_events(cx).await;
        defmt::info!("update: finished: {}", finished);
        Ready(finished.map_err(Error::Api))
    }

    pub(super) fn device_dfu_stage_abort(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<()> {
        self.update.node.abort();
        Ready(())
    }

    pub(super) fn device_dfu_stage_event(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<()> {
        Ready(())
    }

    pub(super) fn close_device_dfu_stage_event(&mut self, _cx: &mut Context<'_, impl EventOut>) {}

    pub(super) fn sideband_device_dfu_stage_event(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }
}

// ww_dfu::StageBulk at device.dfu.bulk
impl ServerState {
    pub(super) fn device_dfu_bulk_begin_bulk(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        target: Target,
        header: PlanHeader<'_>,
        total_len: Bytes<u32>,
        ack_every: AckEvery,
    ) -> Reply<'_, Session> {
        let every = ack_every.value().map_or(0, |bytes| bytes.get());
        let node = &mut self.update.node;
        let begun = node.begin_bulk(target, header.as_slice(), total_len.get(), every);
        Ready(begun.map_err(Error::Api))
    }

    pub(super) fn credit_device_dfu_bulk_plan(&mut self) -> &mut SinkCredit {
        &mut self.update.plan_credit
    }

    pub(super) async fn sideband_device_dfu_bulk_plan(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }

    pub(super) async fn write_device_dfu_bulk_plan(
        &mut self,
        cx: &mut Context<'_, impl EventOut>,
        value: PlanSegment<'_>,
    ) {
        let update = &mut self.update;
        let ack = update
            .node
            .segment(value.offset.get(), value.data.as_slice());
        // the segment is consumed: its bytes are free again
        update.plan_credit.free(update.plan_credit.last_item_len());
        if let Some(ack) = ack {
            let sent = server_impl::stream_data_ser()
                .device()
                .dfu()
                .bulk()
                .plan_ack_send(&ack, cx)
                .await;
            // the host asks for the state again when an acknowledgement is lost
            if sent.is_err() {
                cnt!(update_acks_lost: u32);
            }
        }
        self.send_update_events(cx).await;
    }

    pub(super) fn device_dfu_bulk_plan_ack(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
    ) -> RpcResult<()> {
        Ready(())
    }

    pub(super) fn close_device_dfu_bulk_plan_ack(&mut self, _cx: &mut Context<'_, impl EventOut>) {}

    pub(super) fn sideband_device_dfu_bulk_plan_ack(
        &mut self,
        _cx: &mut Context<'_, impl EventOut>,
        _sideband: StreamSideband,
    ) -> Option<StreamSideband> {
        None
    }
}
