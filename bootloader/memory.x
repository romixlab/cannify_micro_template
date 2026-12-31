/* The flash of the B129A with the bootloader, the preset `stm32g0b1ce-in-place` of chunky (src/layout.rs checks it):

     0x08000000   64K  this bootloader
     0x08010000  438K  the application's slot
     0x0807D800    2K  STATE, the progress record of an update
     0x0807E000    8K  SETTINGS, written by the application only */
MEMORY
{
  /* The link fails above 62 KB (63488 bytes): the last 2 of the 64 KB stay free, for a fix that needs room. They are in
     flash bank 1, as ES0548 2.2.10 asks for code */
  FLASH : ORIGIN = 0x08000000, LENGTH = 62K
  SETTINGS : ORIGIN = 0x0807E000, LENGTH = 8K

  /* The lower 64 of 144 KB: what the application keeps over a reset in the upper 80 KB stays as it is */
  RAM : ORIGIN = 0x20000000, LENGTH = 64K
}

/* SETTINGS: offsets relative to the start of flash (ORIGIN(FLASH)), for cannify_micro_board::settings */
__settings_start = ORIGIN(SETTINGS) - ORIGIN(FLASH);
__settings_end = ORIGIN(SETTINGS) + LENGTH(SETTINGS) - ORIGIN(FLASH);
