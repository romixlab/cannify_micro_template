# cannify_micro_boot

This crate holds what the bootloader of the B129A (`bootloader/`) and the application behind it agree on: the boot
word, the product number of an image, and the decision whether a start runs the application or stays in the
bootloader. It has no hardware access, so its tests run on a PC: `cargo test -p cannify_micro_boot`.

The feature `app` adds what the application needs (`src/app.rs`): the slot's address and length, the reading of the
slot's descriptor, the rule that says when the application is healthy, and where its reboots go.
