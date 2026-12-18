// Shared lanes for planScan / planMap. All queue and dependency edits hold
// the group latch. A ready task owns its own continuation, not a lane stack.
// Group: epoch@108, cursor@112, closing@116, lane count@120, cap@124,
// kernel-cleared tids@1280..1312, temporary CPU affinity bitmap@1312.
// Work: phase@56 (0 direct, 1 draft, 2 queued, 3 running, 4 committed),
// predecessor addresses@60,64, either@68, cursor@72, sum@76, slice end@80,
// viability@84, DFS parent@88, immutable escaped source site@96.
.Lnotify:
    inc dword ptr [rbx+108]
    lea rax, [rbx+108]
    // Return the current cause, including a deadline observed in poll.
    jmp .Lsignal_epoch
.Lwake:
    push rcx
    push r11
    push rdi
    push rsi
    push rdx
    mov rdi, rax
    mov esi, 1                 // FUTEX_WAKE
    mov edx, 2147483647
    mov eax, 202
    syscall
    pop rdx
    pop rsi
    pop rdi
    pop r11
    pop rcx
    ret
.Lsignal_epoch:
    call .Lwake
    mov eax, [rbx+16]
    ret

.Lplan:
    mov rbx, [rdi]
    mov r15, rdi
    mov r14, rsi
    mov [r14+40], rbx
    mov eax, [rbx+32]
    inc eax
    mov [r14+48], eax
    mov dword ptr [r14+56], 1
    mov dword ptr [r14+32], 1
    // Grow to two base lanes, one per admission. Until admission succeeds
    // ownership stays with the caller, even if the second clone fails.
    call .Llock
    cmp dword ptr [rbx+120], 2
    jae .Ladmit
    call .Ladd_lane
    test rax, rax
    js .Lunlock
    jmp .Ladmit

// Caller holds the latch. The new lane starts with an empty stack and
// acquires the same latch before looking at the queue or its own tid.
.Ladd_lane:
    mov esi, [rbx+120]
    lea rdx, [rbx+rsi*4+1280]
    shl esi, 12
    lea rsi, [rbx+rsi+8192]
    mov edi, 0x350f00
    mov r10, rdx
    mov eax, 56
    syscall
    test rax, rax
    jz .Llane
    js .Lret
    inc dword ptr [rbx+120]
    ret

// On batch release or dependency completion, count large ready jobs,
// including running ones. Never allocate a thread for a blocked edge.
.Lexpand:
    cmp dword ptr [rbx+16], 0
    jne .Lret
    cmp dword ptr [rbx+120], 8
    jae .Lret
    mov ecx, [rbx+36]
    xor r9d, r9d
.Ldemand:
    test ecx, ecx
    jz .Lcounted
    dec ecx
    mov eax, [rbx+rcx*4+40]
    cmp dword ptr [rax+20], 65536
    jb .Ldemand
    cmp dword ptr [rax+12], 0
    jne .Ldemand
    cmp dword ptr [rax+56], 3
    je .Lready_large
    cmp dword ptr [rax+56], 2
    jne .Ldemand
    cmp qword ptr [rax+60], 0
    je .Lready_large
    cmp dword ptr [rax+68], 0
    je .Ldemand
    cmp dword ptr [rax+60], 0
    je .Lready_large
    cmp dword ptr [rax+64], 0
    jne .Ldemand
.Lready_large:
    inc r9d
    jmp .Ldemand
.Lcounted:
    cmp r9d, 2
    jbe .Lret
    cmp r9d, [rbx+120]
    jbe .Lret
    push rdi
    push rsi
    push rdx
    cmp dword ptr [rbx+124], 0
    jne .Lgrow
    xor edi, edi
    mov esi, 1024
    lea rdx, [rbx+1312]
    mov eax, 204               // sched_getaffinity; no POPCNT requirement
    syscall
    test eax, eax
    jle .Lcap
    xor ecx, ecx
.Lword:
    sub eax, 8
    mov rsi, [rdx+rax]
.Lbit:
    test rsi, rsi
    jz .Lnext_word
    lea rdi, [rsi-1]
    and rsi, rdi
    inc ecx
    cmp ecx, 8
    jb .Lbit
    jmp .Lset_cap
.Lnext_word:
    test eax, eax
    jnz .Lword
.Lset_cap:
    mov [rbx+124], ecx
.Lgrow:
    mov eax, [rbx+120]
    cmp eax, [rbx+124]
    jae .Lexpanded
    cmp eax, r9d
    jae .Lexpanded
    call .Ladd_lane
    test rax, rax
    jns .Lgrow
.Lcap:
    // Already admitted: failed affinity queries or optional clones must
    // not reject work or keep retrying for the remainder of this group.
    mov eax, [rbx+120]
    mov [rbx+124], eax
.Lexpanded:
    pop rdx
    pop rsi
    pop rdi
    ret

.Lshutdown:
    push rdi
    call .Llock
    mov dword ptr [rbx+116], 1
    call .Lnotify
    call .Lunlock
    lea rdi, [rbx+1280]
.Ljoin_lane:
    mov edx, [rdi]
    test edx, edx
    jz .Lnext_tid
    xor esi, esi               // FUTEX_WAIT with a shared key
    xor r10d, r10d
    mov eax, 202
    syscall
    jmp .Ljoin_lane
.Lnext_tid:
    add rdi, 4
    lea rax, [rbx+1312]
    cmp rdi, rax
    jb .Ljoin_lane
    pop rdi
    ret

.Lrun:
    mov rbx, [rdi]
    mov eax, 11
    test rbx, rbx
    jz .Lret
    call .Llock
    test eax, eax
    jnz .Lunlock
    call .Lrelease_batch
    jmp .Lunlock
.Lrelease_batch:
    // Keep the waiter's RSI, EDX and RDI intact. Stopped targets have
    // already left the draft and must not start an unrelated batch.
    mov ecx, [rbx+36]
    xor eax, eax
.Lrelease_next:
    test ecx, ecx
    jz .Lreleased
    dec ecx
    mov r9d, [rbx+rcx*4+40]
    cmp dword ptr [r9+56], 1
    jne .Lrelease_next
    mov dword ptr [r9+56], 2
    mov eax, 1
    jmp .Lrelease_next
.Lreleased:
    test eax, eax
    jz .Lret
    call .Lexpand
    call .Lnotify
    mov eax, 1
    ret

// Pick under the latch, execute outside it. Waiting for a predecessor
// consumes no execution lane. Epoch comparison prevents lost wakeups.
.Llane:
    call .Llock
.Lpick:
    cmp dword ptr [rbx+116], 0
    jne .Lworker_exit
    mov ecx, [rbx+36]
    mov edi, [rbx+112]
.Lsearch:
    test ecx, ecx
    jz .Lsleep
    dec ecx
    cmp edi, [rbx+36]
    jb .Lindex
    xor edi, edi
.Lindex:
    mov r14d, [rbx+rdi*4+40]
    inc edi
    cmp dword ptr [r14+56], 2
    je .Lqueued
    cmp dword ptr [r14+56], 1
    jne .Lsearch
    cmp dword ptr [rbx+16], 0
    je .Lsearch
    jmp .Lclaim
.Lqueued:
    mov eax, [rbx+16]
    or eax, [r14+12]
    jnz .Lclaim
    cmp dword ptr [r14+68], 0
    jne .Leither
    cmp qword ptr [r14+60], 0
    jne .Lsearch
    jmp .Lclaim
.Leither:
    cmp dword ptr [r14+60], 0
    je .Lclaim
    cmp dword ptr [r14+64], 0
    jne .Lsearch
.Lclaim:
    mov [rbx+112], edi
    mov dword ptr [r14+56], 3
    call .Lunlock
    mov r13, [r14+24]
    mov eax, [r14+72]
    lea r13, [r13+rax*4]
    mov r15d, [r14+20]
    sub r15d, eax
    mov ebp, [r14+76]
    mov r12d, [r14+52]
    xor ecx, ecx
    mov eax, r15d
    sub eax, 4096
    cmovb eax, ecx
    mov [r14+80], eax
    jmp .Lchunk
.Lslice_end:
    test r15d, r15d
    jz .Lcomplete
    call .Llock
    add dword ptr [r14+72], 4096
    mov [r14+76], ebp
    mov dword ptr [r14+56], 2
    jmp .Lpick
.Lsleep:
    mov edx, [rbx+108]
    call .Lunlock
    lea rdi, [rbx+108]
    xor esi, esi
    xor r10d, r10d
    mov eax, 202
    syscall
    jmp .Llane
.Lplan_commit:
    mov dword ptr [r14+56], 4
    // Erase every incoming weak edge *before* a parent can reap this
    // handle. Recycled pages can never satisfy a later prerequisite.
    mov ecx, [rbx+36]
.Lfollowers:
    test ecx, ecx
    jz .Lpublish_plan
    dec ecx
    mov edi, [rbx+rcx*4+40]
    cmp [rdi+60], r14d
    jne .Lsecond
    mov dword ptr [rdi+60], 0
.Lsecond:
    cmp [rdi+64], r14d
    jne .Lfollowers
    mov dword ptr [rdi+64], 0
    jmp .Lfollowers
.Lpublish_plan:
    mov dword ptr [r14+32], 0
    lea rax, [r14+32]
    call .Lwake
    call .Lexpand
    call .Lnotify
    jmp .Lpick

// ESI=root, EDX/ECX=targets, R9D=either, R10=source site. Registry
// membership alone is insufficient: all three must still be drafts.
.Lafter:
    mov rbx, [rdi]
    mov eax, 11
    test rbx, rbx
    jz .Lret
    call .Llock
    test eax, eax
    jnz .Lunlock
    mov eax, 14
    cmp [rsi+40], rbx
    jne .Lunlock
    cmp [rdx+40], rbx
    jne .Lunlock
    cmp [rcx+40], rbx
    jne .Lunlock
    cmp dword ptr [rsi+56], 1
    jne .Lunlock
    cmp dword ptr [rdx+56], 1
    jne .Lunlock
    cmp dword ptr [rcx+56], 1
    jne .Lunlock
    mov eax, 15
    cmp qword ptr [rsi+96], 0
    jne .Lunlock
    mov [rsi+60], edx
    mov [rsi+64], ecx
    mov [rsi+68], r9d
    mov [rsi+96], r10
    mov r14, rsi
    mov r15, rdi
    // Least fixed point, not simple cycle detection: a disjunction may
    // have a viable escape. A stopped predecessor has a path to commit.
    mov ecx, [rbx+36]
.Lreset:
    dec ecx
    mov esi, [rbx+rcx*4+40]
    xor eax, eax
    cmp dword ptr [rsi+56], 1
    setne al
    mov [rsi+84], rax
    test ecx, ecx
    jnz .Lreset
.Lround:
    xor r11d, r11d
    mov ecx, [rbx+36]
.Lpossible:
    dec ecx
    mov esi, [rbx+rcx*4+40]
    cmp dword ptr [rsi+84], 0
    jne .Ladvance
    mov eax, [rsi+60]
    mov edx, [rsi+64]
    test eax, eax
    jz .Lfirst_ready
    cmp dword ptr [rax+84], 0
    jne .Lfirst_ready
    cmp dword ptr [rsi+68], 0
    je .Ladvance
    jmp .Lneed_second
.Lfirst_ready:
    cmp dword ptr [rsi+68], 0
    jne .Lviable
.Lneed_second:
    test edx, edx
    jz .Lviable
    cmp dword ptr [rdx+84], 0
    je .Ladvance
.Lviable:
    mov dword ptr [rsi+84], 1
    inc r11d
.Ladvance:
    test ecx, ecx
    jnz .Lpossible
    cmp dword ptr [r14+84], 0
    jne .Laccept
    test r11d, r11d
    jnz .Lround

    // DFS only over blocked alternatives, in rule order. There can be at
    // most sixteen live nodes. A prior valid graph can close only via root.
    mov [rbx+1200], r14d
    mov ecx, 1
.Ldfs:
    dec ecx
    mov r13d, [rbx+rcx*4+1200]
    mov edx, 60
.Ledge:
    mov esi, [r13+rdx]
    cmp esi, r14d
    je .Lcycle
    test esi, esi
    jz .Lskip_edge
    cmp qword ptr [rsi+84], 0
    jne .Lskip_edge
    mov [rsi+88], r13d
    mov [rbx+rcx*4+1200], esi
    inc ecx
.Lskip_edge:
    add edx, 4
    cmp edx, 68
    jb .Ledge
    test ecx, ecx
    jnz .Ldfs
    jmp .Lrollback
.Lcycle:
    cmp dword ptr [r15+12], 0
    jne .Lrollback
    xor r11d, r11d
.Lpath:
    mov [rbx+r11*4+1200], r13d
    inc r11d
    cmp r13d, r14d
    je .Ldescribe
    mov r13d, [r13+88]
    jmp .Lpath
.Ldescribe:
    lea rdi, [r15+16]
    lea rsi, [rip+.Ldeadlock]
    call .Lcopy
.Lsite:
    dec r11d
    mov r13d, [rbx+r11*4+1200]
    call .Llabel
    lea rsi, [rip+.Lat]
    call .Lcopy
    mov rsi, [r13+96]
    call .Lcopy
    lea rsi, [rip+.Larrow]
    call .Lcopy
    test r11d, r11d
    jnz .Lsite
    mov r13, r14               // close the path at the newly registered root
    call .Llabel
    sub rdi, r15
    sub edi, 16
    mov [r15+12], edi
.Lrollback:
    mov qword ptr [r14+60], 0
    mov dword ptr [r14+68], 0
    mov qword ptr [r14+96], 0
    mov eax, 13
    jmp .Lunlock
.Llabel:
    mov al, 35
    stosb
    mov eax, [r13+48]
    mov ecx, 10
    xor r9d, r9d
.Ldigit:
    xor edx, edx
    div ecx
    add edx, 48
    push rdx
    inc r9d
    test eax, eax
    jnz .Ldigit
.Lemit_digit:
    pop rax
    stosb
    dec r9d
    jnz .Lemit_digit
    ret
.Ldeadlock: .asciz "task dependency deadlock: "
.Lat: .asciz " at "
.Larrow: .asciz " -> "
// Parent-only range reservation and the size assertion follow in ranges.S.
