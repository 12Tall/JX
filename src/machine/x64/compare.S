// Relocation-free deep comparison. The two inputs remain rooted by the caller.
// No mutation, user calls, allocation, or recursion during a walk.
// RDI, RSI = values, EDX = two type descriptors, RCX = string pool,
// R9 = record layouts, R10 = exclusive demand-zero scratch for this walk.
.pushsection .rodata.jx_compare,"a",@progbits
.balign 4
.global jx_compare
.hidden jx_compare
jx_compare:
.long .Lcmp_end - .Lcmp_begin
.equ .Lcmp_limit, {limit}
.equ .Lcmp_mask, 2 * .Lcmp_limit - 1
.equ .Lcmp_log, 16 * .Lcmp_limit
.equ .Lcmp_stack, 20 * .Lcmp_limit
.Lcmp_begin:
    push rbp
    push rbx
    push r8
    push r12
    push r13
    push r14
    push r15
    mov r12, rcx
    mov r13, r9
    mov r14, r10
    xor r15d, r15d
    lea rbp, [r14+.Lcmp_stack]
    mov rbx, rbp
    mov r11d, .Lcmp_limit
.Lcmp_visit:
    sub r11d, 1
    jb .Lcmp_exhausted
    // Each half encodes array depth above a one-byte leaf kind.
    movzx eax, dx
    mov ecx, edx
    shr ecx, 16
    // A variant box contributes no extra visit. Null stays a zero
    // with descriptor 12. The upper bound of the tags precedes the record
    // table, with u16 payload descriptors immediately before that bound.
    cmp eax, 12
    jne .Lcmp_unbox_right
    neg edi
    jz .Lcmp_unbox_right
    mov eax, [rdi+8]
    sub eax, [r13-4]
    cdqe
    movzx eax, word ptr [r13+rax*2-4]
    mov rdi, [rdi+20]
.Lcmp_unbox_right:
    cmp ecx, 12
    jne .Lcmp_values
    neg esi
    jz .Lcmp_values
    mov ecx, [rsi+8]
    sub ecx, [r13-4]
    movsxd rcx, ecx
    movzx ecx, word ptr [r13+rcx*2-4]
    mov rsi, [rsi+20]
.Lcmp_values:
    cmp eax, 256
    jae .Lcmp_array
    // Leaf 9 is i64 and 10 is f64. Mixed i32 comparisons are exact.
    test eax, eax
    jnz .Lcmp_not_int
    cmp ecx, 9
    je .Lcmp_extend_left
    cmp ecx, 10
    je .Lcmp_float_left
.Lcmp_not_int:
    test ecx, ecx
    jnz .Lcmp_same
    cmp eax, 9
    je .Lcmp_extend_right
    cmp eax, 10
    je .Lcmp_float_right
.Lcmp_same:
    cmp eax, ecx
    jne .Lcmp_no
    cmp eax, 9
    je .Lcmp_long
    cmp eax, 14                  // u64: the same bits, and only with a u64
    je .Lcmp_long
    cmp eax, 10
    je .Lcmp_float
    cmp eax, 3
    je .Lcmp_record
    cmp eax, 11
    je .Lcmp_object
    cmp eax, 2
    je .Lcmp_text
    cmp edi, esi
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_extend_left:
    movsxd rdi, edi
    jmp .Lcmp_long
.Lcmp_extend_right:
    movsxd rsi, esi
.Lcmp_long:
    cmp rdi, rsi
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_float_left:
    cvtsi2sd xmm0, edi
    jmp .Lcmp_rhs
.Lcmp_float_right:
    cvtsi2sd xmm1, esi
    movq xmm0, rdi
    jmp .Lcmp_ordered
.Lcmp_float:
    movq xmm0, rdi
.Lcmp_rhs:
    movq xmm1, rsi
.Lcmp_ordered:
    ucomisd xmm0, xmm1
    jp .Lcmp_no
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_text:
    call .Lcmp_same_text
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_same_text:
    // Pool offsets and heap handles both resolve to [length, scalars, bytes].
    test edi, edi
    js .Lcmp_left_heap
    add rdi, r12
    jmp .Lcmp_right
.Lcmp_left_heap:
    neg edi
    add rdi, 4
.Lcmp_right:
    test esi, esi
    js .Lcmp_right_heap
    add rsi, r12
    jmp .Lcmp_bytes
.Lcmp_right_heap:
    neg esi
    add rsi, 4
.Lcmp_bytes:
    mov ecx, [rdi]
    cmp ecx, [rsi]
    jne .Lcmp_text_done
    lea rdi, [rdi+8]
    lea rsi, [rsi+8]
    repe cmpsb
.Lcmp_text_done:
    ret
.Lcmp_array:
    cmp ecx, 256
    jb .Lcmp_no
    neg edi
    neg esi
    mov r8d, [rdi+32]
    cmp r8d, [rsi+32]
    jne .Lcmp_no
    mov edx, ecx
    shl edx, 16
    or edx, eax
    sub edx, 0x01000100
    xor r9d, r9d
    jmp .Lcmp_pair
.Lcmp_object:
    // Skip two empty lists. For shared objects, probe the memo table
    // before walking either property list to determine the exact count.
    neg edi
    neg esi
    mov r8d, [rdi+20]
    or r8d, [rsi+20]
    mov r9, -1
    jmp .Lcmp_pair
.Lcmp_record:
    // Compare actual nominal tags even when the static view is a base class.
    neg edi
    neg esi
    mov eax, [rdi+8]
    cmp eax, [rsi+8]
    jne .Lcmp_no
    not eax
    mov r9d, [r13+rax*4]
    add r9, r13
    mov r8d, [r9]
    add r9, 4
.Lcmp_pair:
    test r8d, r8d
    jz .Lcmp_next
    // Open addressing, load <= 1/2. Full pointer pairs distinguish one
    // shared child compared against two different children on the right.
    mov rax, rdi
    shl rax, 32
    or rax, rsi
    mov rcx, 0x9e3779b97f4a7c15
    imul rcx, rax
    shr rcx, {shift}
.Lcmp_probe:
    mov r10, [r14+rcx*8]
    test r10, r10
    jz .Lcmp_insert
    cmp r10, rax
    je .Lcmp_next
    inc ecx
    and ecx, .Lcmp_mask
    jmp .Lcmp_probe
.Lcmp_insert:
    mov [r14+rcx*8], rax
    mov [r14+r15*4+.Lcmp_log], ecx
    inc r15d
    test r9, r9
    js .Lcmp_properties
    jnz .Lcmp_fields
    mov rdi, [rdi+24]
    mov rsi, [rsi+24]
    jmp .Lcmp_push
.Lcmp_properties:
    // Check both lengths before visiting any child. The frame's descriptor
    // word holds a hint for matching keys in the same insertion order.
    mov edi, [rdi+20]
    mov esi, [rsi+20]
    mov eax, edi
    mov ecx, esi
    xor r8d, r8d
.Lcmp_count:
    neg eax
    jz .Lcmp_counted
    neg ecx
    jz .Lcmp_no
    inc r8d
    mov eax, [rax+24]
    mov ecx, [rcx+24]
    jmp .Lcmp_count
.Lcmp_counted:
    test ecx, ecx
    jnz .Lcmp_no
    mov edx, esi
    jmp .Lcmp_push
.Lcmp_fields:
    add rdi, 20
    add rsi, 20
.Lcmp_push:
    // One 32-byte frame per active ancestor, independent of its width.
    mov [rbx], rdi
    mov [rbx+8], rsi
    mov [rbx+16], r8d
    mov [rbx+20], edx
    mov [rbx+24], r9
    add rbx, 32
.Lcmp_next:
    cmp rbx, rbp
    je .Lcmp_yes
    cmp dword ptr [rbx-16], 0
    jne .Lcmp_child
    sub rbx, 32
    jmp .Lcmp_next
.Lcmp_child:
    dec dword ptr [rbx-16]
    mov rdi, [rbx-32]
    mov rsi, [rbx-24]
    mov r9, [rbx-8]
    test r9, r9
    js .Lcmp_property
    add qword ptr [rbx-32], 4
    add qword ptr [rbx-24], 4
    mov edx, [rbx-12]
    test r9, r9
    jz .Lcmp_load
    mov edx, [r9]
    add qword ptr [rbx-8], 4
.Lcmp_load:
    // Test the entire descriptor so arrays of wide arrays still use handles.
    movzx eax, dx
    cmp eax, 14
    je .Lcmp_left_wide
    sub eax, 9
    cmp eax, 1
    ja .Lcmp_left_word
.Lcmp_left_wide:
    mov rdi, [rdi]
    add qword ptr [rbx-32], 4
    jmp .Lcmp_right_value
.Lcmp_left_word:
    mov edi, [rdi]
.Lcmp_right_value:
    mov ecx, edx
    shr ecx, 16
    cmp ecx, 14
    je .Lcmp_right_wide
    sub ecx, 9
    cmp ecx, 1
    ja .Lcmp_right_word
.Lcmp_right_wide:
    mov rsi, [rsi]
    add qword ptr [rbx-24], 4
    jmp .Lcmp_visit
.Lcmp_right_word:
    mov esi, [rsi]
    jmp .Lcmp_visit
.Lcmp_property:
    // Visit in left insertion order. The right head stays fixed, since
    // matching uses decoded key bytes independently of that order.
    neg edi
    mov eax, [rdi+24]
    mov [rbx-32], eax
    mov ecx, [rdi+20]
    mov eax, [rbx-12]
    neg eax
    jz .Lcmp_find
    push rsi
    mov esi, eax
    call .Lcmp_key
    pop rsi
    jne .Lcmp_find
    mov esi, eax
    jmp .Lcmp_found
.Lcmp_find:
    // A missing key differs from a present null value.
    neg esi
    jz .Lcmp_no
    call .Lcmp_key
    je .Lcmp_found
    mov esi, [rsi+24]
    jmp .Lcmp_find
.Lcmp_key:
    cmp ecx, [rsi+20]
    je .Lcmp_key_done
    push rcx
    push rdi
    push rsi
    mov edi, ecx
    mov esi, [rsi+20]
    call .Lcmp_same_text
    pop rsi
    pop rdi
    pop rcx
.Lcmp_key_done:
    ret
.Lcmp_found:
    mov eax, [rsi+24]
    mov [rbx-12], eax
    mov edi, [rdi+28]
    mov esi, [rsi+28]
    mov edx, 0x000c000c
    jmp .Lcmp_visit
.Lcmp_yes:
    mov eax, 1
    jmp .Lcmp_clear
.Lcmp_no:
    xor eax, eax
    jmp .Lcmp_clear
.Lcmp_exhausted:
    mov eax, -1
.Lcmp_clear:
    // All exits, including failure, clear only the occupied buckets.
    test r15d, r15d
    jz .Lcmp_return
    dec r15d
    mov ecx, [r14+r15*4+.Lcmp_log]
    mov qword ptr [r14+rcx*8], 0
    jmp .Lcmp_clear
.Lcmp_return:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r8
    pop rbx
    pop rbp
    ret
.Lcmp_end:
.org jx_compare + 1024
.popsection
