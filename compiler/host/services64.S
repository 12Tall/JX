// ABI adapter for the shared Linux read_text.S and platform.S routines.
// R10 points to [initial rsp, exit code, padding].
// ESI/EDX hold untagged arguments. EAX returns a text address or byte count,
// EDX an error index. R12 is unused by read_text.S and carries scratch state.
.pushsection .rodata.jx_read_text,"a",@progbits
.balign 4
.global jxc_services
.hidden jxc_services
jxc_services:
.long .Lfs_end - .Ladapter
.Ladapter:
    push r12
    push rsi
    push r10
    push rdi
    push r13                    // arena cursor, committed only for a read
    push rbx                    // bounds: end, base, grow callback
    mov r12, rsp
    xor r9d, r9d                // success byte count for writes
    cmp edi, 10                 // currentDir has no arguments
    je .Lready
    cmp edi, 12
    jne .Lcheck_join
    // The native array is dynamic. Check a bounded prefix before any
    // element is dereferenced as text, without changing array constraints.
    mov ecx, [rdx]
    cmp ecx, {max_args}+1
    jbe .Largs
    mov ecx, {max_args}+1
.Largs:
    mov r8, [rdx+8]
.Larg_check:
    test ecx, ecx
    jz .Lfirst_text
    dec ecx
    cmp dword ptr [r8+rcx*8+4], 3
    je .Larg_check
    mov edx, -1
    jmp .Ldone
.Lcheck_join:
    cmp edi, 3
    jne .Lcheck_input
    // joinPath still reads both adapted strings while filling its result.
    // Leave space for a maximum-length result and the allocation header.
    add r13, {max_path}+13
.Lcheck_input:
    cmp edi, 1
    je .Lready
    cmp edi, 2
    je .Lready
.Lfirst_text:
    mov r8, rsi
    call .Ladapt_text
    mov rsi, rax
    cmp edi, 3
    je .Lsecond_text
    cmp edi, 4
    jne .Lready
.Lsecond_text:
    mov r8, rdx
    call .Ladapt_text
    mov rdx, rax
.Lready:
    push r9
    lea rcx, [rip+.Lindices]
    lea rax, [rip+.Lallocate]
    call .Lfs_begin
    pop r9
    mov edi, [r12+16]
    cmp edi, 12
    je .Ldone                   // child exit code
    cmp edi, 7
    je .Ldir_result_path
    cmp edi, 8
    je .Ldir_result_path
    sub edi, 4
    cmp edi, 2
    jbe .Lwrite_result
    test eax, eax
    jz .Ldone                   // error or empty input
    neg eax                     // shared text handle -> its allocation
    add eax, 4                  // skip refcount and swap the two lengths
    rol qword ptr [rax], 32
    jmp .Ldone
.Ldir_result_path:
    mov eax, [r12+32]           // original path, never the adapted copy
    jmp .Ldone
.Lwrite_result:
    mov eax, r9d
.Ldone:
    pop rbx
    pop r13
    pop rdi
    pop r10
    pop rsi
    pop r12
    ret

// The input may be a read-only literal. Copy into uncommitted arena space
// with [bytes, scalars] for the shared service. No copied input is retained
// by the time a read allocates its result.
.Ladapt_text:
    mov r9d, [r8+4]
    lea rax, [r13+r9+8]
    push rdi
    push rsi
    cmp rax, [rbx]
    jbe .Lcopy_input
    mov rdi, rbx
    mov rsi, rax
    call [rbx+16]
.Lcopy_input:
    mov rdi, r13
    mov r13, rax
    mov rax, rdi
    mov rcx, [r8]
    rol rcx, 32
    mov [rdi], rcx
    add rdi, 8
    lea rsi, [r8+8]
    mov ecx, r9d
    rep movsb
    pop rsi
    pop rdi
    ret

// The production allocator preserves ECX (bytes) and EDX (scalars).
// Its caller writes the scalar count and payload starting at offset 8.
.Lallocate:
    mov rax, [r12+8]
    lea rdi, [rax+rcx+19]
    and rdi, -8
    // read_text owns RBX here. Recover the bounds from the adapter frame
    // and grow for the bytes actually read, not the user's read limit.
    mov rsi, [r12]
    cmp rdi, [rsi]
    jbe .Lfile_commit
    xchg rsi, rdi
    call [rdi+16]
    mov rdi, rsi
.Lfile_commit:
    mov [r12+8], rdi
    mov [rax+4], ecx
    ret
.Lindices:
    .long 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
.popsection
