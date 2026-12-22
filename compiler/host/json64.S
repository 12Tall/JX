// jxc Linux x86-64 JSON writer. RDI = one tagged JX word, RSI = class
// layout table, R10 = decimal formatter when f64 is enabled.
// The arena is append-only. Build in the unused tail and
// advance R13 only after a complete document fits. Return a tagged string
// or a negative status. The arena can grow without moving the input.
.pushsection .rodata.jxc_json,"a",@progbits
.balign 4
.global jxc_json
.hidden jxc_json
jxc_json:
.long .Ljs_end - .Ljs_begin
.Ljs_begin:
    push rbp
    push r12
    push r14
    push r15
    mov rbp, rsi
    xor r12d, r12d              // bytes
    xor r14d, r14d              // scalars
    mov r15d, {max_values}
    xor r11d, r11d              // depth
    call .Ljs_value
    test eax, eax
    js .Ljs_failed
    mov [r13], r14d
    mov [r13+4], r12d
    mov eax, r13d
    bts rax, 32
    bts rax, 33
    lea r13, [r13+r12+15]
    and r13, -8
    jmp .Ljs_done
.Ljs_failed:
    cdqe
.Ljs_done:
    pop r15
    pop r14
    pop r12
    pop rbp
    ret

.Ljs_byte:
    cmp r12d, {max_bytes}
    jae .Ljs_full
    lea rdx, [r13+r12+8]
    cmp rdx, [rbx]
    jb .Ljs_room
    push rdi
    push rsi
    mov rdi, rbx
    lea rsi, [rdx+1]
    call [rbx+16]               // preserves AL, depth, byte address and counters
    pop rsi
    pop rdi
.Ljs_room:
    mov [rdx], al
    inc r12d
    and al, 0xc0
    cmp al, 0x80
    je .Ljs_ok
    inc r14d
.Ljs_ok:
    xor eax, eax
    ret
.Ljs_full:
    mov eax, -1
    ret

.Ljs_value:
    mov eax, -2
    sub r15d, 1
    jb .Ljs_return
    cmp rdi, -1                 // uninitialized constructor field
    je .Ljs_missing
    mov rdx, rdi
    shr rdx, 32
    jz .Ljs_int
    cmp edx, 3
    je .Ljs_quote
    ja .Ljs_container
    lea rsi, [rip+.Ljs_null]
    mov ecx, 4
    cmp edx, 2
    je .Ljs_copy
    lea rsi, [rip+.Ljs_true]
    test edi, edi
    jnz .Ljs_copy
    lea rsi, [rip+.Ljs_false]
    inc ecx
    jmp .Ljs_copy
.Ljs_null:
    .ascii "null"
.Ljs_true:
    .ascii "true"
.Ljs_false:
    .ascii "false"
.Ljs_missing:
    mov eax, -5
    ret
.Ljs_int:
    movsxd rdi, edi
    jmp .Ljs_integer

// Each frame saves the cursor, end, and key source. Arrays have no
// keys (0), dynamic objects interleave keys and values (1), and classes
// store only values, with key names in a table of relative displacements.
.Ljs_container:
    mov eax, -8                  // opaque value
    cmp edx, 65539
    ja .Ljs_return
    cmp edx, 65538
    jb .Ljs_composite
    mov edi, edi
    jne .Ljs_float
    mov rdi, [rdi]
    jmp .Ljs_integer
.Ljs_float:
    // Format into a private stack buffer. Preserve recursion depth and
    // the callback across the aligned SysV call and the bounded copy.
    push r10
    push r11
    mov rax, rsp
    and rsp, -16
    sub rsp, 48
    mov [rsp+32], rax
    mov rsi, rsp
    mov r8d, 3
    call r10
    mov ecx, eax
    mov eax, -6
    test ecx, ecx
    jz .Ljs_float_done
    mov rsi, rsp
    call .Ljs_copy
.Ljs_float_done:
    mov rsp, [rsp+32]
    pop r11
    pop r10
    ret
.Ljs_composite:
    mov eax, -3
    cmp r11d, {max_depth}
    jae .Ljs_return
    inc r11d
    mov edi, edi
    cmp edx, 65536
    jae .Ljs_dynamic
    cmp edx, 4
    je .Ljs_array
    sub edx, 5
    lea rsi, [rbp+rdx*4]
    movsxd rdx, [rsi]
    lea rsi, [rsi+rdx+4]
    mov ecx, [rsi]
    mov eax, -7                 // class has private component slots
    test ecx, ecx
    js .Ljs_return
    add rsi, 4
    mov al, 123
    jmp .Ljs_open
.Ljs_array:
    xor esi, esi
    mov al, 91
    jmp .Ljs_sequence
.Ljs_dynamic:
    mov esi, 1
    mov al, 123
.Ljs_sequence:
    mov ecx, [rdi]
    mov rdi, [rdi+8]
.Ljs_open:
    lea rcx, [rdi+rcx*8]
    push rsi
    push rcx
    push rdi
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    cmp rdi, rcx
    je .Ljs_close
.Ljs_item:
    mov rsi, [rsp+16]
    cmp rsi, 1
    jb .Ljs_payload
    je .Ljs_pair
    movsxd rdi, [rsi]
    lea rdi, [rsi+rdi+4]
    add qword ptr [rsp+16], 4
    jmp .Ljs_name
.Ljs_pair:
    mov rdi, [rsp]
    mov edi, [rdi]
    add qword ptr [rsp], 8
.Ljs_name:
    call .Ljs_key
    test eax, eax
    js .Ljs_leave
.Ljs_payload:
    mov rdi, [rsp]
    mov rdi, [rdi]
    add qword ptr [rsp], 8
    call .Ljs_value
    test eax, eax
    js .Ljs_leave
    mov rdi, [rsp]
    cmp rdi, [rsp+8]
    je .Ljs_close
    mov al, 44
    call .Ljs_byte
    test eax, eax
    jns .Ljs_item
    jmp .Ljs_leave
.Ljs_close:
    mov al, 93
    cmp qword ptr [rsp+16], 0
    je .Ljs_finish
    mov al, 125
.Ljs_finish:
    call .Ljs_byte
.Ljs_leave:
    add rsp, 24
    dec r11d
    ret
