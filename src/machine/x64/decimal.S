// Shortest fixed-point binary64 display, including the VM's midpoint rule.
// Relocation-free x86-64 helper. RDI = bits, RSI = output (at least 343 bytes).
// Return RSI unchanged and RDX = length. Preserve R8 and callee-saved regs.
// Use exact integer ratios, so output is independent of FP rounding mode.
.pushsection .rodata.jx_decimal,"a",@progbits
.balign 4
.global jx_decimal
.hidden jx_decimal
// Frame offsets in bytes. R starts at RBP.
.equ .Ldec_S, 144
.equ .Ldec_lower, 288
.equ .Ldec_upper, 432
.equ .Ldec_gap, 576
.equ .Ldec_digits, 720
jx_decimal:
.long .Ldec_end - .Ldec_start
.Ldec_start:
    push rbp
    push rbx
    push rsi
    mov rbx, rsi
    // Five 18-limb integers, then 32 bytes for up to 17 digits.
    // S is at most 2^1076. R is below 10*S during digit generation.
    // The margins grow with R until a decimal candidate is in range.
    sub rsp, 752
    mov rbp, rsp
    mov rax, rdi
    btr rax, 63
    test rax, rax
    jz .Ldec_zero
    mov rdx, 0x7ff0000000000000
    cmp rax, rdx
    ja .Ldec_nan
    test rdi, rdi
    jns .Ldec_abs
    mov byte ptr [rbx], '-'
    inc rbx
.Ldec_abs:
    cmp rax, rdx
    je .Ldec_inf

    // R/S = (4 * significand) * 2^(max(exponent, 1) - 1077).
    // The distances to the two rounding midpoints are 2 units, except
    // below a normal power of two above the smallest normal (1 unit).
    mov rsi, rax
    mov rdi, rbp
    xor eax, eax
    mov ecx, 90
    rep stosq
    mov rcx, rsi
    shr rcx, 52
    shl rsi, 12
    shr rsi, 12
    mov r10d, esi
    and r10d, 1
    xor r10d, 1                 // even significands include both endpoints
    mov edi, 2
    test ecx, ecx
    jz .Ldec_subnormal
    cmp ecx, 1
    je .Ldec_normal
    test rsi, rsi
    jnz .Ldec_normal
    dec edi
.Ldec_normal:
    bts rsi, 52
    jmp .Ldec_ratio
.Ldec_subnormal:
    inc ecx
.Ldec_ratio:
    shl rsi, 2
    sub ecx, 1077
    jns .Ldec_large
    neg ecx
    bts qword ptr [rbp+.Ldec_S], rcx
    mov [rbp], rsi
    mov [rbp+.Ldec_lower], rdi
    mov qword ptr [rbp+.Ldec_upper], 2
    jmp .Ldec_scale
.Ldec_large:
    mov qword ptr [rbp+.Ldec_S], 1
    mov eax, ecx
    shr eax, 6
    lea rax, [rbp+rax*8]
    xor edx, edx
    shld rdx, rsi, cl
    shl rsi, cl
    mov [rax], rsi
    mov [rax+8], rdx
    // Bit indices are relative to the start of the margin, even at
    // a limb boundary.
    lea edx, [rcx+1]
    bts qword ptr [rbp+.Ldec_upper], rdx
    cmp edi, 1
    cmove edx, ecx
    bts qword ptr [rbp+.Ldec_lower], rdx

    // Scale S until R < S. R9D counts digits before the decimal point.
.Ldec_scale:
    xor r9d, r9d
    xor r11d, r11d
.Ldec_scale_den:
    mov rdi, rbp
    lea rsi, [rbp+.Ldec_S]
    call .Ldec_cmp
    jb .Ldec_next
    mov rdi, rsi
    call .Ldec_ten
    inc r9d
    jmp .Ldec_scale_den
.Ldec_skip:
    dec r9d
.Ldec_next:
    mov rdi, rbp
    call .Ldec_ten
    lea rdi, [rbp+.Ldec_lower]
    call .Ldec_ten
    lea rdi, [rbp+.Ldec_upper]
    call .Ldec_ten
    mov rdi, rbp
    lea rsi, [rbp+.Ldec_S]
    test r11d, r11d
    jnz .Ldec_digit
    call .Ldec_cmp
    jb .Ldec_skip
.Ldec_digit:
    mov byte ptr [rbp+r11+.Ldec_digits], '0'
.Ldec_divide:
    call .Ldec_cmp
    jb .Ldec_bounds
    call .Ldec_sub
    inc byte ptr [rbp+r11+.Ldec_digits]
    jmp .Ldec_divide

    // Decimal candidates are the prefix and prefix + 1. Their distances
    // from the exact value are R and S-R, respectively.
.Ldec_bounds:
    inc r11d
    lea rdi, [rbp+.Ldec_gap]
    mov ecx, 18
    rep movsq
    lea rdi, [rbp+.Ldec_gap]
    mov rsi, rbp
    call .Ldec_sub
    lea rsi, [rbp+.Ldec_upper]
    call .Ldec_cmp
    setb dl
    sete al
    and al, r10b
    or dl, al
    mov rdi, rbp
    lea rsi, [rbp+.Ldec_lower]
    call .Ldec_cmp
    jb .Ldec_low_ok
    ja .Ldec_low_bad
    test r10d, r10d
    jnz .Ldec_low_ok
.Ldec_low_bad:
    test dl, dl
    jz .Ldec_next
    jmp .Ldec_up
.Ldec_low_ok:
    test dl, dl
    jz .Ldec_render
    lea rsi, [rbp+.Ldec_gap]
    call .Ldec_cmp
    jb .Ldec_render             // equal distances round away from zero
.Ldec_up:
    cmp byte ptr [rbp+r11+.Ldec_digits-1], '9'
    jne .Ldec_increment
    dec r11d
    jnz .Ldec_up
    inc r9d
    inc r11d
    mov byte ptr [rbp+.Ldec_digits], '1'
    jmp .Ldec_render
.Ldec_increment:
    inc byte ptr [rbp+r11+.Ldec_digits-1]

.Ldec_render:
    mov rdi, rbx
    lea rsi, [rbp+.Ldec_digits]
    test r9d, r9d
    jg .Ldec_integer
    mov word ptr [rdi], 0x2e30  // "0."
    add rdi, 2
    mov ecx, r9d
    neg ecx
    mov al, '0'
    rep stosb
    jmp .Ldec_copy
.Ldec_integer:
    cmp r9d, r11d
    jl .Ldec_fraction
    mov ecx, r11d
    rep movsb
    mov ecx, r9d
    sub ecx, r11d
    mov al, '0'
    rep stosb
    jmp .Ldec_done
.Ldec_fraction:
    mov ecx, r9d
    rep movsb
    mov byte ptr [rdi], '.'
    inc rdi
    sub r11d, r9d
.Ldec_copy:
    mov ecx, r11d
    rep movsb
    jmp .Ldec_done
.Ldec_zero:
    mov byte ptr [rbx], '0'
    lea rdi, [rbx+1]
    jmp .Ldec_done
.Ldec_nan:
    mov word ptr [rbx], 0x614e
    mov byte ptr [rbx+2], 'N'
    lea rdi, [rbx+3]
    jmp .Ldec_done
.Ldec_inf:
    mov rax, 0x7974696e69666e49 // Infinity
    mov [rbx], rax
    lea rdi, [rbx+8]
.Ldec_done:
    add rsp, 752
    pop rsi
    pop rbx
    pop rbp
    mov rdx, rdi
    sub rdx, rsi
    ret

// Compare little-endian integers [rdi] and [rsi], returning unsigned flags.
// Preserve RDX so the upper-bound decision survives the lower comparison.
.Ldec_cmp:
    mov ecx, 18
.Ldec_cmp_loop:
    mov rax, [rdi+rcx*8-8]
    cmp rax, [rsi+rcx*8-8]
    jne .Ldec_cmp_end
    dec ecx
    jnz .Ldec_cmp_loop
.Ldec_cmp_end:
    ret

// [rdi] -= [rsi]. DEC and LEA preserve the borrow.
.Ldec_sub:
    mov ecx, 18
    xor edx, edx
.Ldec_sub_loop:
    mov rax, [rsi+rdx*8]
    sbb [rdi+rdx*8], rax
    lea edx, [rdx+1]
    dec ecx
    jnz .Ldec_sub_loop
    ret

.Ldec_ten:
    mov ecx, 18
    xor esi, esi
    mov edx, 10
.Ldec_ten_loop:
    mov rax, [rdi]
    mul rdx
    add rax, rsi
    adc rdx, 0
    mov rsi, rdx
    mov edx, 10
    mov [rdi], rax
    add rdi, 8
    dec ecx
    jnz .Ldec_ten_loop
    ret
.Ldec_end:
.org jx_decimal + 1024
.popsection
