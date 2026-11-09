.section .text.trampoline
.align 12
.globl user_vector
.globl user_restore
user_vector:
    # TODO(task 6): 保存用户寄存器，切换 kernel_satp/kernel_sp 后跳 handler。
    j user_vector

user_restore:
    # TODO(task 6): 切回用户 satp，恢复 TrapContext，执行 sret。
    j user_restore

