/* The firmware behind the CAN bootloader (cargo feature `bootloader`; build.rs takes this file for memory.x).
   The flash is chunky's preset `stm32g0b1ce-in-place`:

     0x08000000   64K  the bootloader (bootloader/)
     0x08010000  438K  this program's slot, the last 128 bytes are its descriptor
     0x0807D800    2K  STATE, the bootloader's record of an update
     0x0807E000    8K  SETTINGS, as without the bootloader

   cannify_micro_boot/tests checks FLASH, RAM and the ASSERT against the constants of src/app.rs. */
MEMORY
{
  /* 438K less the 128-byte descriptor */
  FLASH : ORIGIN = 0x08010000, LENGTH = 448384

  SETTINGS : ORIGIN = 0x0807E000, LENGTH = 8K

  /* 144K less the last 16 bytes, which ask for the ROM bootloader over a reset (src/boot_behind.rs) */
  RAM : ORIGIN = 0x20000000, LENGTH = 147440

  /* TAMP_BKP0R..3R for the BKP counters; TAMP_BKP4R is the boot word, shared with the bootloader */
  BKPSRAM : ORIGIN = 0x4000B100, LENGTH = 0x10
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
   the other flash bank and run wrong instructions. Flash prefetch is on (cannify_micro_board/src/clock.rs), so all code
   stays in bank 1. The slot starts 64 KB into it, so 192 KB are left for code; constants and the initial values of
   data may follow behind it. When this fails: turn prefetch off there and delete this ASSERT, or make the code smaller. */
ASSERT(__etext <= 0x08040000, "code reaches flash bank 2 with prefetch on (ES0548 2.2.10): see memory-bootloader.x");
