ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    ro PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}
SECTIONS {
    . = 0x400000000000;
    .text : { *(.text .text.* .ltext .ltext.*) } :text
    .rodata ALIGN(4096) : { *(.rodata .rodata.* .lrodata .lrodata.*) } :ro
    .data ALIGN(4096) : { *(.data .data.* .ldata .ldata.*) *(.got .got.*) } :data
    .bss ALIGN(16) (NOLOAD) : { *(.bss .bss.* .lbss .lbss.*) *(COMMON) } :data
    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment*) }
}
