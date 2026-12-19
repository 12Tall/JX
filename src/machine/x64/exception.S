// Linux stderr writer for an uncaught JX message. RSI points at a string
// header followed by valid UTF-8. The compiler appends an escape table.
// Only look up ASCII, C1 controls and Unicode line/paragraph separators.
.pushsection .rodata.jx_exception,"a",@progbits
.balign 4
.global jx_exception
.hidden jx_exception
jx_exception:
.long .Lex_table - .Lex_start
.Lex_start:
    mov edx, [rsi]
    add rsi, 8
    lea r10, [rsi+rdx]
    mov r9, rsi
    lea r8, [rip+.Lex_table]
    mov edi, 2
.Lex_next:
    cmp r9, r10
    jae .Lex_flush
    mov r14, r9
    movzx eax, byte ptr [r9]
    inc r9
    cmp al, 128
    jb .Lex_lookup
    cmp al, 0xc2
    jne .Lex_separator
    movzx eax, byte ptr [r9]
    cmp al, 160
    jae .Lex_next
    inc r9
    jmp .Lex_lookup
.Lex_separator:
    cmp al, 0xe2
    jne .Lex_next
    movzx eax, word ptr [r9]
    sub eax, 0xa880
    test eax, 0xfffffeff
    jnz .Lex_next
    shr eax, 8
    add eax, 160
    add r9, 2
.Lex_lookup:
    lea rbx, [r8+rax*8]
    cmp byte ptr [rbx], 0
    je .Lex_next
    mov rdx, r14
    sub rdx, rsi
    jz .Lex_escape
    call .Lex_write
.Lex_escape:
    lea rsi, [rbx+1]
    movzx edx, byte ptr [rbx]
    call .Lex_write
    mov rsi, r9
    jmp .Lex_next
.Lex_flush:
    mov rdx, r10
    sub rdx, rsi
    jz .Lex_done
.Lex_write:
    mov eax, 1
    syscall
    cmp rax, -4
    je .Lex_write
    test rax, rax
    jle .Lex_done
    add rsi, rax
    sub rdx, rax
    jnz .Lex_write
.Lex_done:
    ret
.Lex_table:
.org jx_exception + 256
.popsection
