# Bootloader

This program installs firmware on the B129A over the CAN bus. It lives in the first 64 KB of the flash, checks the
application behind it at every start, and starts the application only when the check passes.

The board has room for one application, so an update overwrites the old one in place. A failed or interrupted update
therefore leaves the board without an application, but never without the bootloader: it never erases its own pages, the
settings, or the option bytes.

> **Anyone on the bus can install firmware.** The images are not signed. The bootloader checks that an image is
> complete and made for this board, but not who made it, and it reports itself as `Unsigned`. Use it for development,
> on a bus where you trust every participant.

## What happens at a start

1. The bootloader joins the bus with the node id and the bit rate from the application's settings.
2. It reads the whole slot and compares it with the hashes in the image.
3. It listens on the bus for 300 ms for a host that wants the board to stay.
4. It starts the application.

The start of the application is delayed by the check and the 300 ms. The check is estimated at one to two seconds for
a slot of 438 KB. This time has not been measured on a board yet.

The board stays in the bootloader in these cases:

- The slot holds no valid image, or an image that was linked for another address.
- The application asked for the bootloader.
- The application started three times and never reported that it is healthy.
- A host called during the listening time.

## Keeping a board in the bootloader

You can reach the bootloader even when the application hangs right after its start. Prepare the call on the host first,
then reset the board or cycle its power. The host has two ways to call:

- It opens a WireWeaver session to the board's node id.
- It sets the board's node id by its unique id (`set_node_id` of the Chorus node API), and names the id as set by a
  person. The id may be the one that the board has already.

Repeat the call about every 50 ms until the board answers. Calls that arrive during the check of the slot count too,
because the received frames wait in a queue.

Both programs report the same unique id, the one of the chip, so a host finds the board by it in either program. When
the settings cannot be read, the bootloader runs at 1 Mbit/s and asks the allocator of the bus for a node id. It never
writes the settings: a node id that it receives lasts until the next reset, and it refuses to change the bit rate.

## Updating

A host installs an image with the traits of `ww_dfu`, which `cannify_micro_boot_api` lists. The product number of the
image is `0x0B129001`, and its layout is `stm32g0b1ce-in-place` of
[chunky](https://github.com/romixlab/chunky_mcu_updater).

The bootloader records each finished block, so an update continues after a power cut. After the last step it checks the
whole slot, answers the host, and starts the application one second later, or as soon as the host asks for it.

A board that stays leaves the bootloader through a finished update, a `reboot` call, or a reset. After three starts
without a healthy application, only an update, a `reboot` call, or a loss of power brings the application back.

## What the application has to do

| Topic | Requirement |
|---|---|
| Address | Link the program at `0x08010000`. All code ends before `0x08040000` (erratum ES0548 2.2.10); constants may follow until the end of the slot. |
| Watchdog | The independent watchdog runs from the start, with a period of about 8 s, and cannot be stopped. Feed it. |
| Boot word | Register `TAMP_BKP4R` holds the `BootWord` of `cannify_micro_boot`. Write it back with `healthy()` once the application works. The bootloader counts the starts. |
| Entering the bootloader | Write the boot word with `reboot(Reboot::Rom)` and reset. |
| Backup registers | Set up the clocks with `cannify_micro_board::clock::config()`. Another clock for the RTC clears the boot word. |
| RAM | The bootloader uses the lower 64 KB. Data that the application keeps over a reset belongs in the upper 80 KB. |

`bedrock_rom_boot::early()` does not fit such an application: it counts the starts itself, and takes the request for
the bootloader as one for the ROM bootloader of the chip.

## Building and flashing

Run `just bootloader` in the root of the repository. The link fails when the program takes more
than 62 KB: the last 2 of its 64 KB stay free, for a later fix that needs room.

The program is built for a small size. It runs without an async executor and without interrupts for its timing, so the
CPU never sleeps while a board stays in the bootloader. It is a node on the bus that hosts find, name, and update, but
it serves no roles of the bus API: a request to a role gets no answer.

The routines that copy, fill, and divide are written in assembly (`src/builtins.rs`), because the standard ones take
3 KB more. Run `just test-bootloader` after a change to them. It checks them on an emulated Cortex-M0, and needs
`qemu-system-arm`.

To put the bootloader on a board, connect the debug probe and run:

```sh
probe-rs download --chip STM32G0B1CETx --probe 0483:374b bootloader/target/thumbv6m-none-eabi/release/cannify_micro_bootloader
probe-rs reset --chip STM32G0B1CETx --probe 0483:374b
```

The firmware in `firmware/` is linked for the start of the flash, so `just flash` replaces the bootloader.
