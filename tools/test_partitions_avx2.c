// Independent scalar oracle for the opt-in, whole-block C benchmark kernel.
#include "../examples/c/partitions_avx2.h"
#include <assert.h>
#include <string.h>

enum { N = 512 };

static void check_case(const int32_t *input, int32_t delta) {
    int64_t sum = 0;
    int32_t expected[N], separate[N + 2], owned[N + 2];
    int valid = 1;
    for (int i = 0; i < N; ++i) {
        int64_t y = delta ? (int64_t)input[i] + delta : (sum += input[i]);
        if (y < INT32_MIN || y > INT32_MAX) {
            valid = 0;
            break;
        }
        expected[i] = (int32_t)y;
    }
    for (int inplace = 0; inplace <= 1; ++inplace) {
        memcpy(owned + 1, input, sizeof expected);
        int32_t *dst = inplace ? owned : separate;
        dst[0] = 17;
        dst[N + 1] = 43;
        assert(transform_avx2(owned + 1, dst + 1, N / 256, delta) == valid);
        assert(dst[0] == 17 && dst[N + 1] == 43);
        if (valid) assert(!memcmp(dst + 1, expected, sizeof expected));
        if (!inplace) assert(!memcmp(owned + 1, input, sizeof expected));
    }
}

int main(void) {
    if (!__builtin_cpu_supports("avx2")) return 77;
    int32_t input[N];
    for (int i = 0; i < N; ++i) input[i] = i % 93 - 37;
    check_case(input, 0);
    check_case(input, 3);
    check_case(input, -2);
    for (int step = -1; step <= 1; step += 2) {
        int32_t limit = step > 0 ? INT32_MAX : INT32_MIN;
        for (int i = 1; i < N; ++i) {
            memset(input, 0, sizeof input);
            input[i - 1] = limit;
            input[i] = step;
            if (i + 1 < N) input[i + 1] = -step;
            check_case(input, 0); // a later prefix can hide the overflow
            check_case(input, step);
        }
        memset(input, 0, sizeof input);
        input[0] = -step;
        input[4] = limit;
        input[5] = step;
        check_case(input, 0); // only a temporary vector subtotal wraps
    }
    return 0;
}
