// Shared by the production and self-hosted ELF writers.
// RDI = text handle or signed integer. .Ljs_byte appends AL, preserving
// RDI, RSI, RCX and R9. A negative EAX propagates the first failure.
.Ljs_key:
    call .Ljs_quote
    test eax, eax
    js .Ljs_return
    mov al, 58
    jmp .Ljs_byte
.Ljs_return:
    ret
.Ljs_quote:
    mov al, 34
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
 .if {jxc}
    // jxc stores the scalar count before the byte length.
    mov edi, edi
    mov ecx, [rdi+4]
 .else
    test edi, edi
    js .Ljs_heap
    mov edi, edi
    add rdi, [rbp+16]
    jmp .Ljs_text
.Ljs_heap:
    neg edi
    add rdi, 4
.Ljs_text:
    mov ecx, [rdi]
 .endif
    lea rsi, [rdi+8]
.Ljs_scan:
    test ecx, ecx
    jz .Ljs_quoted
    movzx edi, byte ptr [rsi]
    inc rsi
    dec ecx
    cmp edi, 34
    je .Ljs_slash
    cmp edi, 92
    je .Ljs_slash
    cmp edi, 32
    jb .Ljs_escape
    cmp edi, 127
    je .Ljs_escape
    cmp edi, 194
    jne .Ljs_separator
    cmp byte ptr [rsi], 160
    jae .Ljs_raw
    movzx edi, byte ptr [rsi]   // U+0080..U+009F
    inc rsi
    dec ecx
    jmp .Ljs_escape
.Ljs_separator:
    cmp edi, 226
    jne .Ljs_raw
    cmp byte ptr [rsi], 128
    jne .Ljs_raw
    movzx eax, byte ptr [rsi+1]
    and al, 254
    cmp al, 168
    jne .Ljs_raw
    movzx edi, byte ptr [rsi+1]
    add edi, 0x1f80            // U+2028 or U+2029
    add rsi, 2
    sub ecx, 2
.Ljs_escape:
    mov al, 92
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
    mov al, 117
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
    shl edi, 16
    mov r9d, 4
.Ljs_hex:
    rol edi, 4
    mov eax, edi
    and eax, 15
    cmp al, 10
    jb .Ljs_digit
    add al, 39
.Ljs_digit:
    add al, 48
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
    dec r9d
    jnz .Ljs_hex
    jmp .Ljs_scan
.Ljs_slash:
    mov al, 92
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
.Ljs_raw:
    mov eax, edi
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
    jmp .Ljs_scan
.Ljs_quoted:
    mov al, 34
    jmp .Ljs_byte

.Ljs_copy:
    test ecx, ecx
    jz .Ljs_ok
.Ljs_more:
    mov al, [rsi]
    inc rsi
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
    dec ecx
    jnz .Ljs_more
    ret
.Ljs_integer:
    mov rax, rdi
    sub rsp, 24
    lea rsi, [rsp+24]
    mov r9d, 10
    xor ecx, ecx
    test rax, rax
    jns .Ljs_digits
    neg rax                      // unsigned magnitude, including INT64_MIN
.Ljs_digits:
    xor edx, edx
    div r9
    add dl, 48
    dec rsi
    mov [rsi], dl
    inc ecx
    test rax, rax
    jnz .Ljs_digits
    test rdi, rdi
    jns .Ljs_integer_copy
    dec rsi
    mov byte ptr [rsi], 45
    inc ecx
.Ljs_integer_copy:
    call .Ljs_copy
    add rsp, 24
    ret

// A u64: every bit is magnitude, and there is no sign.
.Ljs_unsigned_integer:
    mov rax, rdi
    sub rsp, 24
    lea rsi, [rsp+24]
    mov r9d, 10
    xor ecx, ecx
.Ljs_unsigned_digits:
    xor edx, edx
    div r9
    add dl, 48
    dec rsi
    mov [rsi], dl
    inc ecx
    test rax, rax
    jnz .Ljs_unsigned_digits
    jmp .Ljs_integer_copy
