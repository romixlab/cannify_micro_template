/* The firmware behind the swap bootloader (cargo feature `swap`; build.rs takes this file for memory.x).
   The flash is chunky's preset `stm32g0b1ce`:

     0x08000000   16K  the bootloader (swap_bootloader/)
     0x08004000    4K  STATE, how far a swap is and whether the image is on trial
     0x08005000    2K  FLOOR, the version floor
     0x08005800  234K  this program's slot, the last 128 bytes are its descriptor; it ends with flash bank 1
     0x08040000  236K  the slot an update is written to (src/update.rs)
     0x0807B000   12K  free
     0x0807E000    8K  SETTINGS, as in the other layouts

   cannify_micro_boot/tests checks FLASH, SETTINGS and the ASSERT against the constants of src/swap.rs. */
MEMORY
{
  /* 234K less the 128-byte descriptor */
  FLASH : ORIGIN = 0x08005800, LENGTH = 239488

  SETTINGS : ORIGIN = 0x0807E000, LENGTH = 8K

  RAM : ORIGIN = 0x20000000, LENGTH = 144K

  /* TAMP_BKP0R..2R for the BKP counters. The bootloader shares the other two: TAMP_BKP3R is its fault record
     (cannify_micro_boot/src/fault.rs), TAMP_BKP4R the boot word */
  BKPSRAM : ORIGIN = 0x4000B100, LENGTH = 0xC
}

/* SETTINGS: offsets from the start of the flash, not of FLASH, which starts behind the bootloader here */
__settings_start = ORIGIN(SETTINGS) - 0x08000000;
__settings_end = ORIGIN(SETTINGS) + LENGTH(SETTINGS) - 0x08000000;

/* GNU build id (--build-id=sha1 in build.rs): the firmware's identity, a host finds the ELF by it */
SECTIONS
{
  .note.gnu.build-id : ALIGN(4)
  {
    __build_id_start = .;
    KEEP(*(.note.gnu.build-id))
    __build_id_end = .;
  } > FLASH
} INSERT AFTER .rodata;

/* ES0548 2.2.10 (STM32G0B1/G0C1 errata, every silicon revision): a code prefetch can fail on a branch or call into
   the other flash bank and run wrong instructions. Flash prefetch is on (cannify_micro_board/src/clock.rs). The slot
   ends with bank 1, so this holds as long as FLASH is the slot. */
ASSERT(__etext <= 0x08040000, "code reaches flash bank 2 with prefetch on (ES0548 2.2.10): see memory-swap.x");
