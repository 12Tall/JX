// Position-independent Linux x86-64 runtime copied into standalone ELFs.
// No PLT, TLS, libc, host addresses or external relocations. Entry ABI:
// RDI = parent registry; RSI = raw work or argument; EDX = wait milliseconds.
// Preserve RBP, R8 (frame limit), R12 (parent free list) and RSP.
// Parent registry: group*, unjoined:u32, message_length:u32, message[1024].
// Group control page: parent*, lock, fast, cause, first_id, deadline_ns,
// launched, active, work[16] in launch order; error bytes at 128, length at 104.
// Work (one page): heap header, outcome@12, joined@16, len@20, cells@24,
// tid@32, taken@36, group@40, id@48, kernel@52. Upper page = child stack.
// Only the parent edits the registry, counts, ownership and references. The
// child reads detached cells or a retained immutable range and writes only
// its private output and scheduler state protected by the group latch.
.pushsection .rodata.jx_workers,"a",@progbits
.balign 4
.global jx_workers
.hidden jx_workers
jx_workers:
.long .Lend - jx_workers
.long .Lenter - jx_workers, .Lcheck - jx_workers, .Lspawn - jx_workers
.long .Lstop - jx_workers, .Ljoin - jx_workers, .Ldrain - jx_workers
.long .Lleave - jx_workers, .Labort - jx_workers, .Llimit - jx_workers, .Lcancel - jx_workers
.long .Lplan - jx_workers, .Lrun - jx_workers, .Lafter - jx_workers
.long .Lreserve - jx_workers, .Lconfirm - jx_workers

// CLOCK_MONOTONIC, or -1. Preserve all registers except RAX.
.Lnow:
    push rdi
    push rsi
    push rcx
    push r11
    sub rsp, 16
    mov edi, 1
    mov rsi, rsp
    mov eax, 228
    syscall
    test eax, eax
    jnz .Lclock_error
    imul rax, [rsp], 1000000000
    add rax, [rsp+8]
    jmp .Lclock_done
.Lclock_error:
    mov rax, -1
.Lclock_done:
    add rsp, 16
    pop r11
    pop rcx
    pop rsi
    pop rdi
    ret

// RBX = group. Serialize commit, explicit stop, fast failure and deadline.
// No latch holder waits for another thread. TSO permits a plain release store.
.Llock_wait:
    pause
.Llock:
    mov eax, 1
    xchg [rbx+8], eax
    test eax, eax
    jnz .Llock_wait
.Lpoll:
    mov eax, [rbx+16]
    test eax, eax
    jnz .Lret
    cmp qword ptr [rbx+24], 0
    je .Lret
    call .Lnow
    cmp rax, [rbx+24]
    jb .Lzero
    cmp rax, -1
    mov eax, 6
    jne .Lrecord
    mov eax, 8
.Lrecord:
    mov [rbx+16], eax
    jmp .Lnotify
.Lunlock:
    mov dword ptr [rbx+8], 0
.Lret:
    ret
.Lzero:
    xor eax, eax
    ret

.Lenter:
    push r8
    push rdi
    push rsi
    xor edi, edi
    mov esi, 36864             // control page + eight demand-zero lane stacks
    mov edx, 3
    mov r10d, 0x22
    mov r8, -1
    xor r9d, r9d
    mov eax, 9
    syscall
    pop rsi
    pop rdi
    pop r8
    test rax, rax
    jle .Lret
    mov rbx, [rdi]
    mov [rax], rbx
    mov [rax+12], esi
    mov [rdi], rax
    test rbx, rbx
    jz .Lzero
    mov rdx, rax
    call .Llock
    mov rcx, [rbx+24]
    mov [rdx+24], rcx
    // Inherit group stops, not fast-fail or parent unwinding.
    cmp eax, 5
    je .Linherit
    cmp eax, 6
    jne .Lentered
.Linherit:
    mov [rdx+16], eax
.Lentered:
    xor eax, eax
    jmp .Lunlock

.Llimit:
    imul rsi, rsi, 1000000
    call .Lnow
    test rax, rax
    js .Lret
    add rsi, rax
    mov rbx, [rdi]
    call .Llock
    test eax, eax
    jnz .Lrefuse
    cmp qword ptr [rbx+24], 0
    je .Lshorten
    cmp rsi, [rbx+24]
    jae .Lrefuse
.Lshorten:
    mov [rbx+24], rsi
    call .Lpoll
    jmp .Laccept
.Lcancel:
    mov rbx, [rdi]
    call .Llock
    test eax, eax
    jnz .Lrefuse
    mov dword ptr [rbx+16], 5
    call .Lnotify
.Laccept:
    mov eax, 1
    jmp .Lunlock
.Lrefuse:
    xor eax, eax
    jmp .Lunlock
.Labort:
    mov rbx, [rdi]
.Lseal:
    test rbx, rbx
    jz .Lret
    cmp dword ptr [rbx+1272], 0   // parent catch depth, after plan path and before lane IDs
    jne .Lret
    call .Llock
    test eax, eax
    jnz .Lsealed
    mov dword ptr [rbx+16], 7
    call .Lnotify
.Lsealed:
    call .Lunlock
    mov rbx, [rbx]
    jmp .Lseal
.Lcheck:
    mov rbx, [rdi]
    mov eax, 11
    test rbx, rbx
    jz .Lret
    call .Llock
    call .Lunlock
    test eax, eax
    jnz .Lret
    cmp dword ptr [rdi+8], 16
    jb .Lret
    mov eax, 12
    ret

// Work is private until clone succeeds. A failed clone cannot claim the
// delivery. PARENT_SETTID precedes parent return, CHILD_CLEARTID wakes join.
.Lspawn:
    mov rbx, [rdi]
    mov [rsi+40], rbx
    mov eax, [rbx+32]
    inc eax
    mov [rsi+48], eax
    mov r14, rsi
    mov r15, rdi
    mov edi, 0x350f00
    lea rsi, [r14+4096]
    lea rdx, [r14+32]
    mov r10, rdx
    mov eax, 56
    syscall
    test rax, rax
    jz .Lchild
    js .Lret
    call .Llock
.Ladmit:
    inc dword ptr [rbx+32]
    inc dword ptr [r15+8]
    inc dword ptr [r14]
    mov ecx, [rbx+36]
    mov [rbx+rcx*4+40], r14d
    inc dword ptr [rbx+36]
    xor eax, eax
    jmp .Lunlock

// No parent stack, allocator, callbacks or shared interpreter. Validated
// kernels use bounded local frames and return faults in the high word.
.Lchild:
    mov r13, [r14+24]
    mov r15d, [r14+20]
    xor ebp, ebp
    mov r12d, [r14+52]
    mov dword ptr [r14+80], 0
.Lchunk:
    test r15d, r15d
    jz .Lcomplete
    call .Llock
    or eax, [r14+12]
    call .Lunlock
    test eax, eax
    jnz .Lcomplete
    mov r10, [r14+128]         // borrowed input minus output, else zero
.Lcell:
    mov edi, [r13+r10]
    test r12d, r12d
    jnz .Lmap
    add ebp, edi
    jo .Loverflow
    mov eax, ebp
    jmp .Lstore
.Lmap:
    call r12
    mov rdx, rax
    shr rdx, 32
    jnz .Lcommit
.Lstore:
    mov [r13], eax
    add r13, 4
    dec r15d
    cmp r15d, [r14+80]
    je .Lslice_end
    test r15d, 255
    jnz .Lcell
    jmp .Lchunk
.Loverflow:
    mov edx, 3
    jmp .Lcommit
.Lcomplete:
    mov edx, 1
.Lcommit:
    call .Llock
    cmp dword ptr [r14+12], 0
    jne .Lexit
    test eax, eax
    jz .Lpublish
    // 9/10: sibling interrupted by overflow/remainder. 7: unwind stop.
    cmp eax, 5
    jae .Linterrupted
    add eax, 6
.Linterrupted:
    mov edx, eax
    jmp .Loutcome
.Lpublish:
    cmp edx, 1
    je .Loutcome
    cmp dword ptr [rbx+12], 0
    je .Loutcome
    mov [rbx+16], edx
    mov eax, [r14+48]
    mov [rbx+20], eax
.Loutcome:
    mov [r14+12], edx
.Lexit:
    cmp dword ptr [r14+56], 0
    jne .Lplan_commit
    cmp dword ptr [rbx+16], 0
    je .Lworker_exit
    call .Lnotify
.Lworker_exit:
    call .Lunlock
    xor edi, edi
    mov eax, 60
    syscall
    ud2

.Lstop:
    cmp dword ptr [rsi+16], 0
    jne .Lzero
    mov rbx, [rsi+40]
    call .Llock
    or eax, [rsi+12]
    jnz .Lrefuse
    mov dword ptr [rsi+12], 2
    cmp dword ptr [rsi+56], 1
    jne .Lstopping
    mov dword ptr [rsi+56], 2
.Lstopping:
    call .Lnotify
    jmp .Laccept

// EDX=-1 for unlimited, else nonnegative milliseconds. A timeout never
// removes membership. EDX returns whether to release a registry reference.
.Ljoin:
    cmp dword ptr [rsi+16], 0
    jne .Lcached
    mov rbx, [rsi+40]
    call .Llock
    cmp dword ptr [rsi+56], 1
    jne .Lwaiting
    call .Lrelease_batch
.Lwaiting:
    call .Lunlock
    xor r10d, r10d
    test edx, edx
    js .Lwait
    jz .Lprobe
    call .Lnow
    test rax, rax
    js .Lclock_failed
    imul rdx, rdx, 1000000
    add rax, rdx
    mov ecx, 1000000000
    xor edx, edx
    div rcx
    push rdx
    push rax
    mov r10, rsp
.Lwait:
    mov edx, [rsi+32]
    test edx, edx
    jz .Lreaped
    push rdi
    push rsi
    lea rdi, [rsi+32]
    mov esi, 9                 // FUTEX_WAIT_BITSET, absolute monotonic
    mov r9d, -1                // shared key for kernel clear_child_tid
    mov eax, 202
    syscall
    pop rsi
    pop rdi
    cmp eax, -110
    jne .Lwait                 // EINTR, EAGAIN, spurious wakeup
    add rsp, 16
    jmp .Ltimeout
.Lreaped:
    test r10, r10
    jz .Lunlink
    add rsp, 16
    jmp .Lunlink
.Lprobe:
    cmp dword ptr [rsi+32], 0
    je .Lunlink
.Ltimeout:
    xor edx, edx
    xor eax, eax
    ret
.Lclock_failed:
    xor edx, edx
    mov eax, 8
    ret
.Lunlink:
    mov rbx, [rsi+40]
    call .Llock
    lea rcx, [rbx+40]
    mov eax, [rbx+36]
    lea rdx, [rcx+rax*4]
.Lfind:
    cmp [rcx], esi
    je .Lremove
    add rcx, 4
    jmp .Lfind
.Lremove:
    add rcx, 4
    cmp rcx, rdx
    jae .Lremoved
    mov eax, [rcx]
    mov [rcx-4], eax
    jmp .Lremove
.Lremoved:
    dec dword ptr [rbx+36]
    dec dword ptr [rdi+8]
    mov dword ptr [rsi+16], 1
    call .Lunlock
    mov edx, 1
    mov eax, [rsi+12]
    ret
.Lcached:
    xor edx, edx
    mov eax, [rsi+12]
    ret

// Implicit join in launch order. No lock held during a wait or release.
.Ldrain:
    mov rbx, [rdi]
    cmp dword ptr [rbx+36], 0
    je .Lzero
    mov esi, [rbx+40]
    mov edx, -1
    call .Ljoin
    cmp eax, 3
    je .Lfailed
    cmp eax, 4
    jne .Ldrop
.Lfailed:
    push rsi
    mov r9d, eax
    mov r10d, [rsi+48]
    mov edi, [rbx+104]
    lea rdi, [rbx+rdi+128]
    cmp dword ptr [rbx+104], 0
    jne .Lnext_error
    lea rsi, [rip+.Lall]
    cmp dword ptr [rbx+12], 0
    je .Lprefix
    lea rsi, [rip+.Lfast]
    jmp .Lprefix
.Lnext_error:
    lea rsi, [rip+.Lsep]
.Lprefix:
    call .Lcopy
    mov al, 35
    stosb
    mov eax, r10d
    mov ecx, 10
    xor r11d, r11d
.Ldigits:
    xor edx, edx
    div ecx
    add edx, 48
    push rdx
    inc r11d
    test eax, eax
    jnz .Ldigits
.Lnumber:
    pop rax
    stosb
    dec r11d
    jnz .Lnumber
    lea rsi, [rip+.Lover]
    cmp r9d, 3
    je .Lreason
    lea rsi, [rip+.Lrem]
.Lreason:
    call .Lcopy
    sub rdi, rbx
    sub edi, 128
    mov [rbx+104], edi
    pop rsi
.Ldrop:
    mov eax, esi
    neg eax
    ret
.Lcopy:
    lodsb
    test al, al
    jz .Lret
    stosb
    jmp .Lcopy

// At most 16 failures (each < 48 ASCII bytes), a prefix and a stop reason.
// Preserve the first dynamic diagnostic across outer error cleanup.
.Lleave:
    mov rbx, [rdi]
    call .Lshutdown
    mov rcx, [rbx]
    mov [rdi], rcx
    call .Lpoll
    mov r9d, eax
    mov ecx, [rbx+104]
    test ecx, ecx
    jz .Lfree
    mov r9d, 13
    cmp dword ptr [rdi+12], 0
    jne .Lfree
    mov r10, rdi
    add rdi, 16
    lea rsi, [rbx+128]
    rep movsb
    cmp eax, 5
    je .Lcancelled
    cmp eax, 6
    jne .Lsave
    lea rsi, [rip+.Lexpired]
    jmp .Lappend
.Lcancelled:
    lea rsi, [rip+.Lstopped]
.Lappend:
    call .Lcopy
.Lsave:
    sub rdi, r10
    sub edi, 16
    mov [r10+12], edi
.Lfree:
    mov rdi, rbx
    mov esi, 36864
    mov eax, 11
    syscall
    mov eax, r9d
    ret
.Lall: .asciz "parallel all: "
.Lfast: .asciz "parallel: "
.Lsep: .asciz "; "
.Lover: .asciz ": worker i32 overflow"
.Lrem: .asciz ": worker remainder by zero"
.Lexpired: .asciz "; task group deadline exceeded"
.Lstopped: .asciz "; task group cancelled"
// The scheduler, loan registry and size assertion follow in plan.S and ranges.S.
