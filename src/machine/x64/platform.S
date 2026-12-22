// Continuation of read_text.S. All operations share its status table,
// checked UTF-8 decoder, allocation callback and cleanup paths.
.Lplatform:
    cmp edi, 10
    je .Los_cwd
    cmp edi, 11
    je .Los_env
    mov r15d, edi
    cmp edi, 9
    jne .Los_path
    cmp edx, {max_limit}
    ja .Lfs_bad_limit
    lea ebp, [rdx+1]
.Los_path:
    call .Lfs_path
    jc .Lfs_bad_path
    mov rdi, rsp
    rep movsb
    mov byte ptr [rdi], 0
    cmp r15d, 12
    je .Los_run
    cmp r15d, 9
    je .Ldir_open
    mov rdi, rsp
    cmp r15d, 7
    jne .Ldir_remove
    mov eax, 83                     // mkdir(path, 0700)
    mov esi, 448
    syscall
    mov edx, 8                      // AlreadyExists
    cmp eax, -17
    je .Lfs_error
    jmp .Ldir_result
.Ldir_remove:
    mov eax, 84                     // rmdir never follows a final symlink
    syscall
    mov edx, 13                     // NotEmpty
    cmp eax, -39
    je .Lfs_error
.Ldir_result:
    test eax, eax
    js .Lfs_open_error
    xor edx, edx                    // caller retains the path
    jmp .Lfs_error

.Los_cwd:
    mov eax, 79                     // getcwd includes the terminator
    mov rdi, rsp
    mov esi, {max_path}+1
    syscall
    mov edx, 6
    cmp eax, -34                    // ERANGE
    je .Lfs_error
    test eax, eax
    js .Lfs_open_error
    mov edx, 3
    cmp byte ptr [rsp], 47          // reject Linux "(unreachable)" prefix
    jne .Lfs_error
    lea r15d, [rax-1]
    mov r13, rsp
    xor ebp, ebp
    jmp .Lfs_decode

.Los_env:
    mov edx, 12                     // InvalidName
    call .Lfs_path
    jc .Lfs_error
    mov r14, rsi
    mov r15d, ecx
    mov rdi, rsi
    mov al, 61
    repne scasb
    je .Lfs_error
    mov r8, [r10]                   // initial rsp
    mov rax, [r8]
    lea r8, [r8+rax*8+16]           // skip argc, argv, NULL
.Los_env_next:
    mov rdi, [r8]
    add r8, 8
    test rdi, rdi
    jz .Los_env_missing
    mov rsi, r14
    mov ecx, r15d
    repe cmpsb                      // name contains no NUL
    jne .Los_env_next
    cmp byte ptr [rdi], 61
    jne .Los_env_next
    lea r13, [rdi+1]
    jmp .Lfs_borrowed
.Los_env_missing:
    mov edx, 3
    jmp .Lfs_error

.Ldir_open:
    mov eax, 257                    // openat, DIRECTORY | NONBLOCK | CLOEXEC
    mov edi, -100
    mov rsi, rsp
    mov edx, 0x90800
    xor r10d, r10d
    syscall
    cmp eax, -4
    je .Ldir_open
    test eax, eax
    js .Lfs_open_error
    mov r14d, eax
    mov eax, 9
    xor edi, edi
    mov esi, ebp
    mov edx, 3
    mov r10d, 0x22
    mov r8, -1
    xor r9d, r9d
    syscall
    cmp rax, -4095
    jae .Lfs_close_error
    mov r13, rax
    xor r15d, r15d
.Ldir_batch:
    mov eax, 217                    // getdents64 into the path scratch page
    mov edi, r14d
    mov rsi, rsp
    mov edx, {max_path}+1
    syscall
    cmp eax, -4
    je .Ldir_batch
    test eax, eax
    js .Lfs_read_error
    jz .Lfs_close
    lea r8, [rsp+rax]
.Ldir_entry:
    cmp rsi, r8
    je .Ldir_batch
    lea rdi, [rsi+20]               // d_name starts at offset 19
    cmp rdi, r8
    ja .Ldir_io
    movzx ecx, word ptr [rsi+16]    // d_reclen includes padding
    cmp ecx, 20
    jb .Ldir_io
    lea r9, [rsi+rcx]
    cmp r9, r8
    ja .Ldir_io
    add rsi, 19
    mov rdi, rsi
    sub ecx, 19
    xor eax, eax
    repne scasb
    jne .Ldir_io
    sub rdi, rsi
    dec edi
    jz .Ldir_io
    cmp byte ptr [rsi], 46
    jne .Ldir_copy
    cmp edi, 1
    je .Ldir_next
    cmp edi, 2
    jne .Ldir_copy
    cmp byte ptr [rsi+1], 46
    je .Ldir_next
.Ldir_copy:
    mov ecx, edi
    test r15d, r15d
    jz .Ldir_fit
    mov byte ptr [r13+r15], 0       // NUL between names, never after last
    inc r15d
.Ldir_fit:
    lea eax, [r15+rcx]
    cmp eax, ebp
    jae .Ldir_large
    lea rdi, [r13+r15]
    mov r15d, eax
    rep movsb
.Ldir_next:
    mov rsi, r9
    jmp .Ldir_entry
.Ldir_large:
    mov r15d, ebp
    jmp .Lfs_close
.Ldir_io:
    mov eax, -5
    jmp .Lfs_read_error

// runProcess. RDX is the array descriptor, R9 the text pool.
// A private mapping holds pipe fds, status, empty envp, argv and argument
// bytes. The parent owns this mapping through wait4 on its specific child.
.if (64 + 8 * ({max_args} + 2)) > 4096
.error "argv exceeds the first page"
.endif
.Los_run:
    mov r14, rdx
    mov rdi, rsp
.Los_slash:
    mov al, [rdi]
    inc rdi
    test al, al
    jz .Lfs_bad_path
    cmp al, 47
    jne .Los_slash
    mov edx, 6
.if {jxc}
    cmp dword ptr [r14], {max_args}
.else
    cmp dword ptr [r14+32], {max_args}
.endif
    ja .Lfs_error
    mov ebp, 4096+{max_arg_bytes}
    push r9
    mov eax, 9
    xor edi, edi
    mov esi, ebp
    mov edx, 3
    mov r10d, 0x22
    mov r8, -1
    xor r9d, r9d
    syscall
    pop r9
    cmp rax, -4095
    jae .Lfs_io_error
    mov r13, rax
    mov [r13+64], rsp               // argv[0] = executable path
.if {jxc}
    mov r8d, [r14]                  // native JX array length and tagged words
    mov r14, [r14+8]
.else
    mov r8d, [r14+32]
    mov r14, [r14+24]
.endif
    lea rdi, [r13+4096]
    xor r15d, r15d
.Los_arg:
    cmp r15d, r8d
    je .Los_pipe                    // trailing NULL from zeroed mapping
.if {jxc}
    mov esi, [r14+r15*8]            // tag checked by services64.S
    mov ecx, [rsi+4]                // byte count after scalar count
.else
    mov esi, [r14+r15*4]
    test esi, esi
    js .Los_managed_arg
    add rsi, r9
    jmp .Los_arg_text
.Los_managed_arg:
    neg esi
    add rsi, 4                      // skip reference count
.Los_arg_text:
    mov ecx, [rsi]
.endif
    add rsi, 8
    lea rax, [rdi+rcx+1]
    sub rax, r13
    mov edx, 6                      // including argument terminators
    cmp rax, rbp
    ja .Lfs_unmap
    mov [r13+r15*8+72], rdi
    mov edx, 14                     // InvalidArgument on embedded NUL
    test ecx, ecx
    jz .Los_arg_end
.Los_arg_byte:
    lodsb
    test al, al
    jz .Lfs_unmap
    stosb
    dec ecx
    jnz .Los_arg_byte
.Los_arg_end:
    xor eax, eax
    stosb
    inc r15d
    jmp .Los_arg

.Los_pipe:
    mov eax, 293                    // pipe2(O_CLOEXEC) for exec failure only
    mov rdi, r13
    mov esi, 0x80000
    syscall
    mov edx, 5
    test eax, eax
    js .Lfs_unmap
    mov eax, 57                     // fork
    syscall
    test eax, eax
    jz .Los_child
    mov r14d, eax
    mov edi, [r13+4]
    mov eax, 3
    syscall
    mov r15d, eax
    test r14d, r14d
    js .Los_pipe_error
.Los_wait:
    mov eax, 61                     // wait4, even if close failed
    mov edi, r14d
    lea rsi, [r13+8]
    xor edx, edx
    xor r10d, r10d
    syscall
    cmp eax, -4
    je .Los_wait
    cmp eax, r14d
    jne .Los_pipe_error
    test r15d, r15d
    js .Los_pipe_error
.Los_read_errno:
    xor eax, eax
    mov edi, [r13]
    lea rsi, [r13+12]
    mov edx, 4
    syscall
    cmp eax, -4
    je .Los_read_errno
    mov r15d, eax
    mov eax, 3
    mov edi, [r13]
    syscall
    mov edx, 5
    test eax, eax
    js .Lfs_unmap
    test r15d, r15d
    jz .Los_exited
    cmp r15d, 4
    jne .Lfs_unmap
    mov eax, [r13+12]
    call .Lfs_file_status
    mov edx, ebx
    jmp .Lfs_unmap
.Los_pipe_error:
    mov edi, [r13]
    mov eax, 3
    syscall
    mov edx, 5
    jmp .Lfs_unmap
.Los_exited:
    mov eax, [r13+8]
    mov edx, 15                     // Signaled
    test al, 127
    jnz .Lfs_unmap
    shr eax, 8
    movzx r15d, al
.if {jxc}
    mov eax, r15d                   // direct i32 in the self-hosted ABI
    xor edx, edx
    jmp .Lfs_release
.else
    mov ecx, r15d
    mov rdi, r13
    xor eax, eax
    rep stosb                       // project the status as a byte count
    jmp .Lfs_decode
.endif
.Los_child:
    mov eax, 59                     // execve, no PATH lookup or shell
    mov rdi, rsp
    lea rsi, [r13+64]
    lea rdx, [r13+16]               // empty environment
    syscall
    mov [r13+12], eax
.Los_exec_failed:
    mov eax, 1                      // atomic four-byte errno, then _exit
    mov edi, [r13+4]
    lea rsi, [r13+12]
    mov edx, 4
    syscall
    cmp eax, -4
    je .Los_exec_failed
    mov eax, 60
    mov edi, 127
    syscall
    ud2
.Lfs_end:
.if {jxc}
.org jxc_services + 4096
.else
.org jx_read_text + 4096
.endif
.popsection
