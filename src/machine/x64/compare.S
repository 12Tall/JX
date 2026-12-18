// Relocation-free deep comparison. The two inputs remain rooted by the caller.
// No mutation, user calls, allocation, or recursion during a walk.
// EDI, ESI = tagged words, EDX = two type descriptors, RCX = string pool,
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
    cmp eax, 256
    jae .Lcmp_array
    cmp eax, ecx
    jne .Lcmp_no
    cmp eax, 3
    je .Lcmp_record
    cmp eax, 2
    je .Lcmp_text
    cmp edi, esi
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_text:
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
    jne .Lcmp_no
    lea rdi, [rdi+8]
    lea rsi, [rsi+8]
    repe cmpsb
    jne .Lcmp_no
    jmp .Lcmp_next
.Lcmp_array:
    cmp ecx, 256
    jb .Lcmp_no
    neg edi
    neg esi
    mov r8d, [rdi+32]
    cmp r8d, [rsi+32]
    jne .Lcmp_no
    sub edx, 0x01000100
    xor r9d, r9d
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
    jnz .Lcmp_fields
    mov rdi, [rdi+24]
    mov rsi, [rsi+24]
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
    add qword ptr [rbx-32], 4
    add qword ptr [rbx-24], 4
    mov edi, [rdi]
    mov esi, [rsi]
    mov edx, [rbx-12]
    mov r9, [rbx-8]
    test r9, r9
    jz .Lcmp_visit
    mov edx, [r9]
    add qword ptr [rbx-8], 4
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
