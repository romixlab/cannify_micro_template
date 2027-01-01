# Swap bootloader

This program starts the firmware of a B129A that has room for two images. The firmware receives an update over CAN or
USB while it runs, and writes it to the second slot. After the next reset this program exchanges the two slots page by
page, and the new image runs on trial. It stays only when it confirms itself.

The bootloader has no link of its own: no CAN and no USB. For a board that has to be reached without a working
application, use the [CAN bootloader](../bootloader/README.md), which has one slot.

> **Anyone who reaches the board can install firmware.** The images are not signed. The bootloader checks that an
> image is complete and made for this board, but not who made it. Its 16 KB have no room for a signature check, and a
> larger bootloader needs another flash layout.

## Flash layout

| Address | Size | Use |
|---|---|---|
| `0x08000000` | 16 KB | this bootloader |
| `0x08004000` | 4 KB | the swap state: how far a swap is, and whether the image is on trial |
| `0x08005000` | 2 KB | the version floor: no older security counter is accepted |
| `0x08005800` | 234 KB | the slot that runs; it ends with flash bank 1 (erratum ES0548 2.2.10) |
| `0x08040000` | 236 KB | the slot an update is written to, one page longer for the swap |
| `0x0807B000` | 12 KB | free |
| `0x0807E000` | 8 KB | the settings, at the same place as in the other layouts |

This is the layout `stm32g0b1ce` of [chunky](https://github.com/romixlab/chunky_mcu_updater).

## What happens at a start

1. The bootloader reads the swap state. A staged image is checked and swapped in. An image that ran on trial and did
   not confirm is swapped out again. A swap that lost its power continues where it stopped.
2. It checks the slot that runs against the hashes in the image.
3. It starts the application, and the independent watchdog with a period of about 8 s.

An update takes the board away for about 15 s, the checks and the swap together (measured on one board). A start
without a swap takes 2 s until the board answers on USB.

| Case | Result |
|---|---|
| The new image confirms | It stays. |
| The new image resets, hangs, or loses power before it confirms | The next start brings the old image back. |
| The running image was confirmed, and then starts three times without becoming healthy | The STM32 ROM bootloader starts, which installs firmware over USB. |
| A check finds no image that can start, or the flash reports an error | The chip resets and the bootloader checks again. |
| Three checks in a row fail | The STM32 ROM bootloader starts. |

A power cycle clears both counts.

## Why the application did not start

The bootloader writes the reason into the backup register `TAMP_BKP3R`, at address `0x4000B10C`. A reset keeps it, also
the one into the STM32 ROM bootloader. A power loss clears it.

- **With a running application:** `cannify last-reset` shows it as the message, for example `bootloader: flash error at
  0x04000, went to the ROM bootloader`. `cannify last-reset --clear` forgets it.
- **With a probe:** read the word at `0x4000B10C`. It reads as 0 while the clock of the register is off. To turn the
  clock on, set bit 10 (`RTCAPBEN`) of `RCC_APBENR1` at `0x4002103C` and keep its other bits.

| Bits | Meaning |
|---|---|
| 31 to 20 | `0xB12`. With any other value the register holds no reason. |
| 19 and 18 | 0: a part of the image cannot be read. 1: the image was refused. 2: the flash reported an error. 3: a confirmed image never became healthy. |
| 17 and 16 | 0: a later check passed. 1 or 2: so many checks in a row failed. 3: the STM32 ROM bootloader was started. |
| 15 to 0 | For 0 and 2, the offset in the flash divided by 8. For 1, the number of the refusal: 1 no sealed image, 2 unknown descriptor format, 3 reserved bytes set, 4 another product, 5 another layout, 6 wrong length, 7 wrong kind of seal, 8 broken seal, 9 below the version floor, 10 hash mismatch, 11 linked for another address. |

Examples: `0xB1270001` is an empty board, `0xB12B0800` a flash error at `0x08004000`, and `0xB12F0000` an image that
never became healthy. The word is defined in `cannify_micro_boot/src/fault.rs`.

## What the application has to do

| Topic | Requirement |
|---|---|
| Address | Link the program at `0x08005800`, as `firmware/memory-swap.x` does. |
| Watchdog | It cannot be stopped. Feed it. |
| Boot word | Register `TAMP_BKP4R` holds the `BootWord` of `cannify_micro_boot`. Write it back with `healthy()` once the application works. |
| Fault record | Register `TAMP_BKP3R` holds why an earlier start failed. Keep counters and other data out of it. |
| Trial | Confirm the image once it is healthy (`firmware/src/update.rs`). |
| RAM | The bootloader uses the lower 64 KB. Data that the application keeps over a reset belongs in the upper 80 KB. |

## Building and flashing

Run `just swap-bootloader` in the root of the repository. The link fails when the program takes more than 16 KB.

`just flash-all-swap` puts the bootloader and the sealed firmware on a board through the probe. The bootloader's file
also erases the swap state and the version floor, because another layout may have left code there. The settings stay.

An application that was flashed through the probe starts as a confirmed one.
