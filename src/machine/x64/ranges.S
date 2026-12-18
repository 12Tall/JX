// Parent-only loan registry. Work: raw retained buffer@104, mode@108
// (1 whole read, 2 range read, 3 range write), lo@112, hi@116, next@120,
// input-output byte displacement@128. Only that immutable displacement is
// consumed by lanes. Output and input are never the same borrowed mapping.
.Lreserve:
    mov ebx, [rsi+104]
    mov ecx, [rsi+112]
    mov edx, [rsi+116]
    mov eax, 16
    cmp ecx, edx
    ja .Lret
    cmp edx, [rbx+20]
    ja .Lret
    mov eax, 17
    cmp dword ptr [rbx+16], 0
    jl .Lret
    cmp dword ptr [rsi+108], 1
    jne .Lrange
    cmp dword ptr [rbx+36], 0
    jne .Lret
    jmp .Lscratch
.Lrange:
    cmp dword ptr [rsi+108], 3
    jne .Loverlaps
    cmp dword ptr [rbx+16], 0
    jne .Lret
.Loverlaps:
    cmp ecx, edx
    je .Lscratch
    mov r9d, [rbx+40]
    xor r10d, r10d
.Lintersection:
    test r9d, r9d
    jz .Lchecked
    cmp [r9+112], edx
    jae .Ldisjoint
    cmp [r9+116], ecx
    jbe .Ldisjoint
    mov r11d, [r9+112]
    cmp r11d, [r9+116]
    je .Ldisjoint
    cmp dword ptr [r9+108], 3
    jne .Lreader
    cmp dword ptr [rsi+108], 3
    jne .Lret
    mov eax, 18
    ret
.Lreader:
    cmp dword ptr [rsi+108], 3
    jne .Ldisjoint
    mov r10d, 1
.Ldisjoint:
    mov r9d, [r9+120]
    jmp .Lintersection
.Lchecked:
    test r10d, r10d
    jnz .Lret
.Lscratch:
    sub edx, ecx
    jz .Lschedule
    push rdi
    push rsi
    push r8
    xor edi, edi
    lea esi, [rdx*4]
    mov edx, 3
    mov r10d, 0x22
    mov r8, -1
    xor r9d, r9d
    mov eax, 9
    syscall
    pop r8
    pop rsi
    pop rdi
    test rax, rax
    js .Lno_scratch
    mov [rsi+24], rax
    mov ecx, [rsi+112]
    mov edx, [rsi+116]
    sub edx, ecx
    mov [rsi+20], edx
    mov rdx, [rbx+24]
    lea rcx, [rdx+rcx*4]
    sub rcx, rax
    mov [rsi+128], rcx
.Lschedule:
    push rbx
    push rsi
    call .Lplan
    pop rsi
    pop rbx
    test rax, rax
    js .Lno_lane
    // The input slot keeps the owner live until admission. Only now publish
    // a permission. Failed admission drops the inert result via frame cleanup.
    inc dword ptr [rbx]
    cmp dword ptr [rsi+108], 1
    jne .Llink_range
    inc dword ptr [rbx+16]
    jmp .Lzero
.Llink_range:
    inc dword ptr [rbx+32]
    mov edx, [rbx+40]
    mov [rsi+120], edx
    mov [rbx+40], esi
    cmp dword ptr [rsi+108], 3
    jne .Lzero
    inc dword ptr [rbx+36]
    jmp .Lzero
.Lno_lane:
    mov eax, 19
    ret
.Lno_scratch:
    mov eax, 20
    ret

// Called once per real confirmation, never on timeout or repeated joins.
// Return raw owner in EAX and the detached list of retained patches in EDX.
// The parent emitter releases both through the ordinary graph worklist.
.Lconfirm:
    xor edx, edx
    mov eax, [rsi+104]
    test eax, eax
    jz .Lret
    cmp dword ptr [rsi+108], 1
    jne .Lconfirm_range
    dec dword ptr [rax+16]
    ret
.Lconfirm_range:
    dec dword ptr [rax+32]
    cmp dword ptr [rsi+108], 3
    jne .Lunlink_range
    cmp dword ptr [rsi+12], 1
    jne .Ldiscard_range
    cmp dword ptr [rsi+20], 0
    je .Ldiscard_range
    inc dword ptr [rsi]       // retain this output until the last range exits
    jmp .Lflush
.Ldiscard_range:
    dec dword ptr [rax+36]
.Lunlink_range:
    lea rcx, [rax+40]
.Lseek_range:
    cmp [rcx], esi
    je .Lfound_range
    mov ecx, [rcx]
    add rcx, 120
    jmp .Lseek_range
.Lfound_range:
    mov edi, [rsi+120]
    mov [rcx], edi
.Lflush:
    cmp dword ptr [rax+32], 0
    jne .Lret
    mov dword ptr [rax+36], 0
    xchg [rax+40], edx
    mov r9d, edx
.Lpatch:
    test r9d, r9d
    jz .Lret
    mov rsi, [r9+24]
    lea rdi, [rsi]
    add rdi, [r9+128]
    mov ecx, [r9+20]
    rep movsd
    push rax
    mov rdi, [r9+24]
    xor esi, esi
    xchg [r9+20], esi
    shl esi, 2
    mov eax, 11
    syscall
    pop rax
    mov r9d, [r9+120]
    jmp .Lpatch
.Lend:
.org jx_workers + 8192
.popsection
