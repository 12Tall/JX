// Same tree, leaf aliases and left/right weights as bench/tree.jx.
const leaves = [];

function grow(id, depth) {
    const node = {value: id % 97, children: []};
    if (depth === 0) {
        leaves.push(node);
    } else {
        node.children.push(grow(2 * id, depth - 1));
        node.children.push(grow(2 * id + 1, depth - 1));
    }
    return node;
}

function score(node) {
    const {value, children} = node;
    if (children.length === 0) { return value; }
    return (value + score(children[0]) * 3 + score(children[1]) * 5) % 1_000_003;
}

const root = grow(1, 11);
const before = score(root);
for (let i = leaves.length - 1; i >= 0; i--) {
    if (i % 3 === 0) { leaves[i].value += i % 31; }
}
console.log(leaves.length, before, score(root), root.children[0] !== root.children[1]);
