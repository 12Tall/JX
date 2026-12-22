ENTRY(parse)
SECTIONS {
 . = 0;
 .header : { LONG(parse) LONG(ADDR(.rela.dyn)) LONG(SIZEOF(.rela.dyn)) LONG(0) }
 .text : { *(.text.entry) *(.text .text.*) *(.rodata .rodata.*) }
 .data : { *(.data .data.* .got .got.*) }
 .rela.dyn : { *(.rela.dyn) }
 .bss : { *(.bss .bss.*) }
 ASSERT(SIZEOF(.bss) == 0, "unexpected zero fill")
 /DISCARD/ : { *(.eh_frame* .gcc_except_table* .comment .note* .debug* .dynamic .dynsym .hash .gnu.hash .dynstr) }
}
