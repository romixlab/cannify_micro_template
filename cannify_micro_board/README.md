# cannify_micro_board

This crate holds what the firmware (`firmware/`) and the bootloader (`bootloader/`) of the B129A have in common: the
clock tree, the set-up of the CAN controller and its transceiver, the node id on the bus, and the settings record in
flash. Both programs use this code, so they run at the same bit rate and answer to the same node id.

It builds only as a dependency of one of the two programs, for `thumbv6m-none-eabi`.
