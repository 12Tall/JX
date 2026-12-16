#include <stdio.h>
#include <stdlib.h>

typedef struct Node {
    int value;
    struct Node *left, *right;
} Node;
static Node *leaves[2048];
static int count;

static Node *grow(int id, int depth) {
    Node *node = calloc(1, sizeof *node);
    if (!node) exit(1);
    node->value = id % 97;
    if (depth == 0) leaves[count++] = node;
    else {
        node->left = grow(2 * id, depth - 1);
        node->right = grow(2 * id + 1, depth - 1);
    }
    return node;
}

static int score(const Node *node) {
    if (!node->left) return node->value;
    return (node->value + 3 * score(node->left) + 5 * score(node->right)) % 1000003;
}

static void destroy(Node *node) {
    if (!node) return;
    destroy(node->left);
    destroy(node->right);
    free(node);
}

int main(void) {
    Node *root = grow(1, 11);
    int before = score(root);
    for (int i = count - 1; i >= 0; --i)
        if (i % 3 == 0) leaves[i]->value += i % 31;
    printf("%d %d %d %s\n", count, before, score(root), root->left != root->right ? "true" : "false");
    destroy(root);
}
