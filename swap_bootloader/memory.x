/* The flash of the B129A with two slots, the preset `stm32g0b1ce` of chunky (cannify_micro_boot/src/swap.rs; its tests
   check this file):

     0x08000000   16K  this bootloader
     0x08004000    4K  STATE, how far a swap is and whether the image is on trial
     0x08005000    2K  FLOOR, the version floor
     0x08005800  234K  the slot that runs; it ends with flash bank 1
     0x08040000  236K  the slot an update is written to, one page longer for the swap
     0x0807B000   12K  free
     0x0807E000    8K  SETTINGS, written by the application only */
MEMORY
{
  /* The link fails above 16 KB */
  FLASH : ORIGIN = 0x08000000, LENGTH = 16K
  /* STATE and FLOOR */
  BLANK : ORIGIN = 0x08004000, LENGTH = 6K
  SETTINGS : ORIGIN = 0x0807E000, LENGTH = 8K

  /* The lower 64 of 144 KB: what the application keeps over a reset in the upper 80 KB stays as it is */
  RAM : ORIGIN = 0x20000000, LENGTH = 64K
}

/* SETTINGS: offsets relative to the start of flash, for cannify_micro_board::settings */
__settings_start = ORIGIN(SETTINGS) - ORIGIN(FLASH);
__settings_end = ORIGIN(SETTINGS) + LENGTH(SETTINGS) - ORIGIN(FLASH);

/* STATE and FLOOR go onto the board erased, together with the bootloader: after another layout these pages hold code,
   which could read as a high version floor. */
SECTIONS
{
  .blank :
  {
    FILL(0xFFFFFFFF);
    LONG(0xFFFFFFFF);
    . += LENGTH(BLANK) - 4;
  } > BLANK
}
