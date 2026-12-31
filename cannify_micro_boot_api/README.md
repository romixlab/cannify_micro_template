# cannify_micro_boot_api

This crate is the WireWeaver API that the bootloader of the B129A (`bootloader/`) serves over CAN: the five traits of
`ww_dfu`. A host needs no generated client for it, because it finds the traits by their global ids.
