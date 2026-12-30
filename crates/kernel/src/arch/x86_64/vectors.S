.altmacro
.macro vector n
    .pushsection .rodata.vectors,"a"
    .quad stub_\n
    .popsection
stub_\n:
    .if !(\n == 8 || (\n >= 10 && \n <= 14) || \n == 17 || \n == 21 || \n == 29 || \n == 30)
        push 0
    .endif
    push \n
    jmp common_trap
.endm

.pushsection .rodata.vectors,"a"
.balign 8
.global vectors
vectors:
.popsection
.text
.set i,0
.rept 256
    vector %i
    .set i,i+1
.endr
.noaltmacro

common_trap:
    cld
    .irp reg,r15,r14,r13,r12,r11,r10,r9,r8,rbp,rdi,rsi,rdx,rcx,rbx,rax
        push \reg
    .endr
    mov rdi,rsp
    sub rsp,512
    fxsave64 [rsp]
    call {dispatch}
    mov rsp,rax
    fxrstor64 [rsp-512]
    .irp reg,rax,rbx,rcx,rdx,rsi,rdi,rbp,r8,r9,r10,r11,r12,r13,r14,r15
        pop \reg
    .endr
    add rsp,16
    iretq
