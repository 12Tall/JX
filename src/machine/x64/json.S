// Relocation-free Linux x86-64 JSON writer. RDI = value, ESI = descriptor,
// EDX = raw destination or zero to measure. RCX = pool, R9 = record table,
// R10 = fixed-point decimal formatter. Return EAX = byte count or negative
// status, ECX = Unicode scalar count. The caller keeps the input rooted.
.pushsection .rodata.jx_json_writer,"a",@progbits
.balign 4
.global jx_json_writer
.hidden jx_json_writer
jx_json_writer:
.long .Ljs_end - .Ljs_begin
.Ljs_begin:
    push rbp
    push rbx
    push r8
    push r12
    push r13
    push r14
    push r15
    push rdi
    push rsi
    push rdx
    push rcx
    push r9
    push r10
    mov rbp, rsp
    xor ebx, ebx                 // depth
    xor r12d, r12d               // bytes
    xor r14d, r14d               // scalars
    mov r15d, {max_values}
    mov r13d, {max_bytes}
    test edx, edx
    jz .Ljs_start
    mov r13d, [rdx+4]            // second pass bounded by the allocation
.Ljs_start:
    call .Ljs_value
    test eax, eax
    js .Ljs_done
    mov eax, r12d
.Ljs_done:
    mov ecx, r14d
    add rsp, 24
    pop rdx
    pop rsi
    pop rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop r8
    pop rbx
    pop rbp
    ret

// AL = byte. Preserve the cursor registers. All multibyte input is verified
// UTF-8. Each byte except a continuation starts one output scalar.
.Ljs_byte:
    cmp r12d, r13d
    jae .Ljs_full
    cmp dword ptr [rbp+24], 0
    je .Ljs_count
    mov rdx, [rbp+24]
    mov [rdx+r12+12], al
.Ljs_count:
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

// The value frame holds the current array/record cursor, count, element
// descriptor, and layout cursor. No recursion past the VM nesting bound.
.Ljs_value:
    sub rsp, 32
    mov eax, -2
    sub r15d, 1
    jb .Ljs_leave
    cmp esi, 12
    jne .Ljs_kind
    neg edi
    jz .Ljs_null
    mov r9, [rbp+8]
    mov eax, [rdi+8]
    sub eax, [r9-4]
    cdqe
    movzx esi, word ptr [r9+rax*2-4]
    mov rdi, [rdi+20]            // boxes are transparent to both budgets
.Ljs_kind:
    cmp esi, 256
    jae .Ljs_array
    cmp esi, 11
    je .Ljs_object
    cmp esi, 3
    je .Ljs_record
    cmp esi, 2
    je .Ljs_string
    cmp esi, 1
    je .Ljs_bool
    test esi, esi
    jz .Ljs_int
    cmp esi, 9
    je .Ljs_long
    cmp esi, 10
    je .Ljs_float
    cmp esi, 14
    je .Ljs_unsigned
    mov eax, -6
.Ljs_leave:
    add rsp, 32
    ret
.Ljs_null:
    mov dword ptr [rsp], 0x6c6c756e
    jmp .Ljs_four
.Ljs_bool:
    test edi, edi
    jz .Ljs_false
    mov dword ptr [rsp], 0x65757274
.Ljs_four:
    mov ecx, 4
    jmp .Ljs_literal
.Ljs_false:
    mov dword ptr [rsp], 0x736c6166
    mov byte ptr [rsp+4], 101
    mov ecx, 5
.Ljs_literal:
    mov rsi, rsp
    call .Ljs_copy
    jmp .Ljs_leave
.Ljs_string:
    call .Ljs_quote
    jmp .Ljs_leave
.Ljs_int:
    movsxd rdi, edi
.Ljs_long:
    call .Ljs_integer
    jmp .Ljs_leave
.Ljs_float:
    call .Ljs_number
    jmp .Ljs_leave
.Ljs_unsigned:
    call .Ljs_unsigned_integer
    jmp .Ljs_leave

.Ljs_array:
    mov eax, -3
    cmp ebx, {max_depth}
    jae .Ljs_leave
    inc ebx
    neg edi
    mov rax, [rdi+24]
    mov [rsp], rax
    mov eax, [rdi+32]
    mov [rsp+8], eax
    sub esi, 256
    mov [rsp+12], esi
    mov al, 91
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    cmp dword ptr [rsp+8], 0
    je .Ljs_array_end
.Ljs_item:
    mov esi, [rsp+12]
    call .Ljs_load
    add [rsp], rcx
    call .Ljs_value
    test eax, eax
    js .Ljs_leave
    dec dword ptr [rsp+8]
    jz .Ljs_array_end
    mov al, 44
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    jmp .Ljs_item
.Ljs_array_end:
    mov al, 93
    jmp .Ljs_close

// Property chains keep insertion order. Each node owns a key, a link to
// its successor and a variant handle (zero for an explicit null).
.Ljs_object:
    mov eax, -3
    cmp ebx, {max_depth}
    jae .Ljs_leave
    inc ebx
    neg edi
    mov edi, [rdi+20]
    mov al, 123
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    neg edi
    jz .Ljs_object_end
.Ljs_property:
    mov [rsp], rdi
    mov edi, [rdi+20]
    call .Ljs_key
    test eax, eax
    js .Ljs_leave
    mov rdi, [rsp]
    mov edi, [rdi+28]
    mov esi, 12
    call .Ljs_value
    test eax, eax
    js .Ljs_leave
    mov rdi, [rsp]
    mov edi, [rdi+24]
    neg edi
    jz .Ljs_object_end
    mov al, 44
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    jmp .Ljs_property

.Ljs_record:
    mov eax, -3
    cmp ebx, {max_depth}
    jae .Ljs_leave
    inc ebx
    neg edi
    mov r9, [rbp+8]
    mov eax, [rdi+8]
    not eax
    mov eax, [r9+rax*4]
    add r9, rax
    mov eax, -5
    mov ecx, [r9]
    test ecx, ecx
    js .Ljs_leave
    add rdi, 20
    mov [rsp], rdi
    mov [rsp+8], ecx
    add r9, 4
    mov [rsp+16], r9
    mov al, 123
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    test ecx, ecx
    jz .Ljs_object_end
.Ljs_field:
    mov r9, [rsp+16]
    mov edi, [r9]
    call .Ljs_key
    test eax, eax
    js .Ljs_leave
    mov r9, [rsp+16]
    mov esi, [r9+4]
    add qword ptr [rsp+16], 8
    call .Ljs_load
    add [rsp], rcx
    call .Ljs_value
    test eax, eax
    js .Ljs_leave
    dec dword ptr [rsp+8]
    jz .Ljs_object_end
    mov al, 44
    call .Ljs_byte
    test eax, eax
    js .Ljs_leave
    jmp .Ljs_field
.Ljs_object_end:
    mov al, 125
.Ljs_close:
    dec ebx
    call .Ljs_byte
    jmp .Ljs_leave

// Only unboxed i64, u64 and f64 consume two words. An array of any of them
// still occupies one word when nested in another array or in a field.
.Ljs_load:
    mov rdi, [rsp+8]
    mov ecx, 4
    cmp esi, 9
    je .Ljs_wide
    cmp esi, 10
    je .Ljs_wide
    cmp esi, 14
    je .Ljs_wide
    mov edi, [rdi]
    ret
.Ljs_wide:
    mov rdi, [rdi]
    mov ecx, 8
    ret

// The existing correctly rounded formatter emits shortest fixed-point
// digits. JSON keeps integral floats distinct, and uses exponents outside
// [1e-4, 1e16). Format the sign separately to retain negative zero.
.Ljs_number:
    // Validate the exponent before charging the sign to the byte budget.
    mov rax, rdi
    shr rax, 52
    and eax, 2047
    cmp eax, 2047
    mov eax, -4
    je .Ljs_return
    btr rdi, 63
    jnc .Ljs_positive
    mov al, 45
    call .Ljs_byte
    test eax, eax
    js .Ljs_return
.Ljs_positive:
    sub rsp, 352
    mov rsi, rsp
    call qword ptr [rbp]
    mov ecx, edx
    lea r10, [rsi+rcx]
    cmp ecx, 17
    jb .Ljs_small
    cmp byte ptr [rsi+16], 46
    je .Ljs_small
    // A decimal point before digit 17 keeps the ordinary notation.
    mov rdi, rsi
    mov ecx, 16
    mov al, 46
    repne scasb
    je .Ljs_small
    lea r11d, [rdx-1]
    jmp .Ljs_scientific
.Ljs_small:
    mov ecx, edx
    cmp ecx, 7
    jb .Ljs_fixed
    cmp dword ptr [rsi], 0x30302e30 // "0.00"
    jne .Ljs_fixed
    cmp word ptr [rsi+4], 0x3030
    jne .Ljs_fixed
    add rsi, 6
    mov r11d, -5
.Ljs_leading:
    cmp byte ptr [rsi], 48
    jne .Ljs_scientific
    inc rsi
    dec r11d
    jmp .Ljs_leading
.Ljs_scientific:
    cmp byte ptr [r10-1], 48
    jne .Ljs_mantissa
    dec r10
    jmp .Ljs_scientific
.Ljs_mantissa:
    mov al, [rsi]
    inc rsi
    call .Ljs_byte
    test eax, eax
    js .Ljs_float_done
    cmp rsi, r10
    je .Ljs_exponent
    mov al, 46
    call .Ljs_byte
    test eax, eax
    js .Ljs_float_done
    mov rcx, r10
    sub rcx, rsi
    call .Ljs_copy
    test eax, eax
    js .Ljs_float_done
.Ljs_exponent:
    mov al, 101
    call .Ljs_byte
    test eax, eax
    js .Ljs_float_done
    movsxd rdi, r11d
    call .Ljs_integer
    jmp .Ljs_float_done
.Ljs_fixed:
    mov rdi, rsi
    mov al, 46
    repne scasb
    mov ecx, edx
    je .Ljs_fraction
    mov word ptr [rsi+rcx], 0x302e
    add ecx, 2
.Ljs_fraction:
    call .Ljs_copy
.Ljs_float_done:
    add rsp, 352
    ret
