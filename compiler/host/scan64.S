// Adapter for the production worker.S runtime. RDI points to a private
// 1040-byte registry followed by 16 work pointers. Only indices cross
// into JX. The caller puts op, index, timeout and the cells on the stack.
.pushsection .rodata.jx_workers,"a",@progbits
.balign 4
.global jxc_scan
.hidden jxc_scan
jxc_scan:
.long .Lend - jxc_scan - 4
    push rbx
    push r14
    push r15
    push rbp
    mov ebp, [rsp+8*5]             // low dword of the array descriptor
    mov eax, [rsp+8*8]
    test eax, eax
    jz .Lscan_enter
    cmp eax, 1
    je .Lscan_leave
    cmp eax, 2
    je .Lscan_check
    cmp eax, 3
    je .Lscan_start
    mov esi, [rsp+8*7]
    cmp eax, 6
    je .Lscan_deadline
    cmp eax, 7
    je .Lscan_cancel
    cmp eax, 8
    je .Lscan_run
    cmp eax, 12
    je .Lscan_abort
    mov ecx, esi
    cmp ecx, 16
    jae .Lscan_error
    lea r14, [rdi+1040+rcx*8]
    mov rsi, [r14]
    test rsi, rsi
    jz .Lscan_error
    cmp eax, 5
    je .Lscan_stop
    cmp eax, 9
    jae .Lscan_edge
    mov edx, [rsp+8*6]
    call .Ljoin
    test eax, eax
    jz .Lscan_return              // timeout retains the entry
    cmp eax, 8
    je .Lscan_return              // clock failure also retains membership
    mov qword ptr [r14], 0
    cmp eax, 1
    jne .Lscan_release
    mov ecx, [rsi+20]
    cmp ecx, [rbp]
    jne .Lscan_mismatch
    mov rdx, [rbp+8]
    jrcxz .Lscan_release
.Lscan_unpack:
    mov r8d, [rsi+4096-4+rcx*4]
    mov [rdx+rcx*8-8], r8
    loop .Lscan_unpack
    jmp .Lscan_release
.Lscan_mismatch:
    mov eax, -1
.Lscan_release:
    push rax
    mov rdi, rsi
    mov esi, [rdi+20]
    lea esi, [rsi*4+4096]
    mov eax, 11
    syscall
    pop rax
    jmp .Lscan_return

.Lscan_enter:
    mov esi, [rsp+8*7]
    call .Lenter
    jmp .Lscan_return
.Lscan_deadline:
    call .Llimit
    jmp .Lscan_return
.Lscan_cancel:
    call .Lcancel
    jmp .Lscan_return
.Lscan_stop:
    call .Lstop
    jmp .Lscan_return
.Lscan_run:
    call .Lrun
    jmp .Lscan_return

// The cleanup stack records a group as a zero-argument defer with size
// marker -8. Stop at the first catch. No handler outside it is exiting.
.Lscan_abort:
    mov rdx, [r15-8]
    mov rbx, [rdi]
.Lscan_frame:
    test rdx, rdx
    jz .Lscan_return
    cmp dword ptr [rdx+24], 4
    je .Lscan_return
    cmp dword ptr [rdx+24], -8
    jne .Lscan_prev
    test rbx, rbx
    jz .Lscan_return
    call .Llock
    test eax, eax
    jnz .Lscan_aborted
    mov dword ptr [rbx+16], 7
    call .Lnotify
.Lscan_aborted:
    call .Lunlock
    mov rbx, [rbx]
.Lscan_prev:
    mov rdx, [rdx]
    jmp .Lscan_frame

// after(root, first, second). Only the host registry holds addresses.
// Keep the bounded source location alive in the worker's control page.
.Lscan_edge:
    mov r9d, eax
    sub r9d, 9
    mov eax, 14
    cmp dword ptr [rsi+56], 1
    jne .Lscan_return
    cmp qword ptr [rsi+96], 0
    jne .Lscan_existing
    mov ecx, [rbp+4]
    cmp ecx, 36
    jbe .Lscan_site
    mov ecx, 36                  // 16 sites and labels fit in 1024 bytes
.Lscan_site:
    lea r10, [rsi+1280]
    push rdi
    push rsi
    mov rdi, r10
    lea rsi, [rbp+8]
    rep movsb
    mov byte ptr [rdi], 0
    pop rsi
    pop rdi
    jmp .Lscan_targets
.Lscan_existing:
    mov r10, [rsi+96]
.Lscan_targets:
    mov edx, [rsp+8*6]
    cmp edx, 256
    jae .Lscan_return
    mov ecx, edx
    and ecx, 15
    shr edx, 4
    mov rdx, [rdi+1040+rdx*8]
    mov rcx, [rdi+1040+rcx*8]
    test rdx, rdx
    jz .Lscan_return
    test rcx, rcx
    jz .Lscan_return
    push r13
    call .Lafter
    pop r13
    jmp .Lscan_return
.Lscan_leave:
    mov rbx, [rdi]                // all children already joined
    mov ebp, [rbx+20]
    call .Lleave
    shl ebp, 4
    or eax, ebp
    jmp .Lscan_return
.Lscan_check:
    call .Lcheck
    jmp .Lscan_return
.Lscan_start:
    // std.task already checked admission. A concurrent failure after
    // that point will be observed at the child's first checkpoint.
    cmp dword ptr [rdi+8], 16
    jae .Lscan_error
    mov eax, [rsp+8*7]
    cmp dword ptr [rax], 256
    ja .Lscan_error
    mov [rsp+8*8], r11            // SysV scalar evaluator
    mov esi, [rbp]
    cmp esi, 1048576
    ja .Lscan_error
    lea esi, [rsi*4+4096]         // control page + packed i32 output
    // MAP_32BIT puts work in the same window as the arena, blocking its
    // in-place mremap when a later buffer grows. Hint a different low
    // address per slot, above the ELF. Never replace an existing mapping.
    xor ecx, ecx
.Lscan_free:
    cmp qword ptr [rdi+1040+rcx*8], 0
    je .Lscan_slot
    inc ecx
    cmp ecx, 16
    jb .Lscan_free
    jmp .Lscan_error
.Lscan_slot:
    // Preserve the plan flag across mmap without passing it to clone.
    shl dword ptr [rsp+8*6], 8
    or [rsp+8*6], ecx
    push rdi
    mov edi, ecx
    shl edi, 23                   // 8 MiB stride for a page + up to 4 MiB
    add edi, 0x10000000
    mov edx, 3
    mov r10d, 0x22                // private anonymous; address is only a hint
    mov r8, -1
    xor r9d, r9d
    mov eax, 9
    syscall
    pop rdi
    test rax, rax
    jle .Lscan_error
    // worker.S stores work addresses in 32-bit group entries. If Linux
    // could not honor the hint, reject an unsuitable mapping before use.
    cmp rax, 0x40000000
    jb .Lscan_mapped
    mov rdi, rax
    mov eax, 11
    syscall
    jmp .Lscan_error
.Lscan_mapped:
    mov rsi, rax
    mov ecx, [rbp]
    mov [rsi+20], ecx
    lea rdx, [rsi+4096]
    mov [rsi+24], rdx
    mov rbp, [rbp+8]
    jrcxz .Lscan_spawn
.Lscan_pack:
    mov eax, [rbp+rcx*8-8]
    mov [rdx+rcx*4-4], eax
    loop .Lscan_pack
.Lscan_spawn:
    mov eax, [rsp+8*7]
    mov ecx, [rax]
    jrcxz .Lscan_ready
    mov [rsi+200], ecx
    mov rdx, [rsp+8*8]
    mov [rsi+192], rdx
    lea rdx, [rip+.Lscan_map]
    mov [rsi+52], edx
    mov rax, [rax+8]
.Lscan_copy:
    mov edx, [rax+rcx*8-8]
    mov [rsi+256+rcx*4-4], edx
    loop .Lscan_copy
.Lscan_ready:
    test dword ptr [rsp+8*6], 256
    jz .Lscan_direct
    call .Lplan
    jmp .Lscan_admitted
.Lscan_direct:
    call .Lspawn
.Lscan_admitted:                  // R14 = work, R15 = registry
    test eax, eax
    jnz .Lscan_rejected
    movzx eax, byte ptr [rsp+8*6]
    mov [r15+1040+rax*8], r14
    jmp .Lscan_return
.Lscan_rejected:
    mov rsi, r14
    mov eax, -1
    jmp .Lscan_release
.Lscan_error:
    mov eax, -1
.Lscan_return:
    mov eax, eax
    pop rbp
    pop r15
    pop r14
    pop rbx
    ret
// The bounded kernel needs less than the remaining 2816 stack bytes.
// R10 is the worker's input offset; preserve it across the SysV call.
.Lscan_map:
    push r10
    lea rsi, [r14+256]
    mov edx, [r14+200]
    call qword ptr [r14+192]
    pop r10
    ret
.popsection
