// Does the value in r8 reach the destination in eax? Return CF on a cycle.
// rsi points to the field counts by class tag minus five. rdx is !ensure.
// The JX arena never moves, even when extending the temporary work queue.
.pushsection .rodata.jxc_edge,"a",@progbits
.balign 4
.global jxc_edge
.hidden jxc_edge
jxc_edge:
.long .Ledge_end - .Ledge_begin
.Ledge_begin:
    push rcx
    push rdi
    push r9
    push r10
    push r11
    push r12
    push r14
    push r15
    mov r12, r13
    mov r14, r13
    // Reserved high word. Not a JX tag, the missing value (-1), or
    // a possible capacity in the low-address arena.
    mov r15, 0xfffffffe00000000
    mov r11, r8
    call .Ledge_add
    jc .Ledge_cycle
.Ledge_next:
    cmp r14, r13
    je .Ledge_clear
    mov r9d, [r14]
    mov ecx, [r14+4]
    mov r11, [r14+8]
    add r14, 16
    cmp ecx, 4
    je .Ledge_array
    cmp ecx, 65536
    jae .Ledge_array
    // The first field is saved in the queue while this node is marked.
    mov ecx, [rsi+rcx*4-20]
    lea r10, [r9+rcx*8]
    add r9, 8
    call .Ledge_add
    jc .Ledge_cycle
    jmp .Ledge_test
.Ledge_array:
    // Array and dynamic object descriptors store length in the low
    // half of the saved word. Ignore unused capacity after a pop.
    mov r9, [r9+8]
    mov ecx, r11d
    lea r10, [r9+rcx*8]
.Ledge_test:
    cmp r9, r10
    jae .Ledge_next
    mov r11, [r9]
    add r9, 8
    call .Ledge_add
    jnc .Ledge_test
.Ledge_cycle:
    mov ecx, 1
    jmp .Ledge_restore
.Ledge_clear:
    xor ecx, ecx
.Ledge_restore:
    cmp r13, r12
    je .Ledge_done
    sub r13, 16
    mov edi, [r13]
    mov r11, [r13+8]
    mov [rdi], r11
    jmp .Ledge_restore
.Ledge_done:
    bt ecx, 0
    pop r15
    pop r14
    pop r12
    pop r11
    pop r10
    pop r9
    pop rdi
    pop rcx
    ret

// Enqueue each reachable container once. No recursive calls or user
// callbacks run while first words are replaced by the private marker.
.Ledge_add:
    mov rcx, r11
    shr rcx, 32
    cmp ecx, 4
    jb .Ledge_skip
    cmp ecx, 65537
    ja .Ledge_skip
    cmp eax, r11d
    je .Ledge_hit
    cmp ecx, 4
    je .Ledge_visit
    cmp ecx, 65536
    jae .Ledge_visit
    cmp dword ptr [rsi+rcx*4-20], 0
    je .Ledge_skip
.Ledge_visit:
    mov edi, r11d
    cmp [rdi], r15
    je .Ledge_skip
    add r13, 16
    call rdx
    mov [r13-16], r11
    mov rcx, [rdi]
    mov [r13-8], rcx
    mov [rdi], r15
.Ledge_skip:
    clc
    ret
.Ledge_hit:
    stc
    ret
.Ledge_end:
.org jxc_edge + 512
.popsection
