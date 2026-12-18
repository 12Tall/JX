// Test-only Win64 adapter for mix(a,b,c,d). The fifth argument points
// to the caller's C callback. The JX leaf has no calls or frame arena.
.text
.globl jx_mix
.seh_proc jx_mix
jx_mix:
    pushq %rdi
    .seh_pushreg %rdi
    pushq %rsi
    .seh_pushreg %rsi
    subq $40, %rsp             // 32-byte shadow store and alignment
    .seh_stackalloc 40
    .seh_endprologue

    movl %ecx, %edi
    movl %edx, %esi
    movl %r8d, %edx
    movl %r9d, %ecx
    call .Lmix

    movl %eax, %ecx            // JX signed i32 result
    movq %rax, %rdx
    shrq $32, %rdx             // high word carries the JX error index
    call *96(%rsp)             // entry RSP + 40, adjusted for 56-byte prologue

    addq $40, %rsp
    popq %rsi
    popq %rdi
    ret
.seh_endproc
.Lmix:
    .incbin "leaf.bin"
