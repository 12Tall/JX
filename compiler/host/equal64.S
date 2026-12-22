// Compare non-text operands RAX and RCX when a program uses boxed
// numbers. Return ZF for == and !=. Scalars and references retain their
// normal word equality. CF indicates a forbidden i64/f64 comparison.
.pushsection .rodata.jxc_equal,"a",@progbits
.balign 4
.global jxc_equal
.hidden jxc_equal
jxc_equal:
.long .Leq_end - .Leq_begin
.Leq_begin:
    mov rdx, rax
    shr rdx, 32
    mov rsi, rcx
    shr rsi, 32
    // Opaque handles above the numeric range compare by identity.
    cmp edx, 65539
    ja .Leq_simple
    cmp esi, 65539
    ja .Leq_simple
    cmp edx, 65538
    jae .Leq_left
    cmp esi, 65538
    jb .Leq_simple
    xchg rax, rcx
    xchg edx, esi
.Leq_left:
    // The left operand is wide. A nonzero tag below 65538 on the
    // right cannot be numeric. Compare integers without f64 rounding.
    mov eax, eax
    test esi, esi
    jz .Leq_int
    cmp esi, 65538
    jb .Leq_return
    mov ecx, ecx
    cmp edx, esi
    jne .Leq_mixed
    cmp edx, 65538
    jne .Leq_float
    mov rdx, [rax]
    cmp rdx, [rcx]
    jmp .Leq_return
.Leq_int:
    cmp edx, 65539
    jne .Leq_widen
    cvtsi2sd xmm0, ecx
    ucomisd xmm0, [rax]
    jp .Leq_unordered
    jmp .Leq_return
.Leq_widen:
    movsxd rcx, ecx
    cmp [rax], rcx
    jmp .Leq_return
.Leq_mixed:
    stc
    ret
.Leq_float:
    movsd xmm0, [rax]
    ucomisd xmm0, [rcx]
    jnp .Leq_return
.Leq_unordered:
    or eax, 1                    // NaN is unequal to every value; clear CF
    ret
.Leq_simple:
    cmp rax, rcx
.Leq_return:
    clc
    ret
.Leq_end:
.org jxc_equal + 256
.popsection
