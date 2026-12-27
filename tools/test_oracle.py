"""Tests for the differential oracle. Only the integration smoke test needs a built jx."""
import os
from pathlib import Path
import shutil
import tempfile
import unittest

import oracle
from oracle import Node, Outcome, Program


class FakeVM(oracle.Backend):
    def __init__(self, outcome):
        super().__init__("vm")
        self.outcome = outcome

    def run(self, source, cwd):
        return self.outcome


class Generation(unittest.TestCase):
    def test_same_seed_same_program(self):
        for seed in (1, 7, 123):
            self.assertEqual(oracle.generate(seed).render(), oracle.generate(seed).render())

    def test_different_seeds_differ(self):
        self.assertGreater(len({oracle.generate(seed).render() for seed in range(20)}), 15)

    def test_blocks_balance_and_names_precede_use(self):
        for seed in range(200):
            text = oracle.generate(seed).render()
            self.assertEqual(text.count("{"), text.count("}"), text)
            for line in text.splitlines():
                head = line.strip()
                for keyword in ("let ", "const "):
                    if head.startswith(keyword):
                        name, init = head[len(keyword):].split(":", 1)[0], head.split("=", 1)[1]
                        self.assertNotIn(name, init.replace(name + "_", ""), line)

    def test_paths_cover_nested_and_alternate_blocks(self):
        inner = Node("print(2)")
        alt = Node("print(3)")
        program = Program([], [Node("if true {", [inner], [alt])])
        nodes = [container[index] for container, index in program.paths()]
        self.assertEqual(nodes[1:], [inner, alt])
        self.assertEqual(program.render(), "if true {\n    print(2)\n} else {\n    print(3)\n}\n")


class LeaseProfile(unittest.TestCase):
    def test_deterministic_and_balanced(self):
        for seed in range(100):
            text = oracle.generate(seed, 14, "leases").render()
            self.assertEqual(text, oracle.generate(seed, 14, "leases").render())
            self.assertEqual(text.count("{"), text.count("}"), text)

    def test_buffers_are_declared_before_the_block_and_probed_at_the_end(self):
        for seed in range(100):
            text = oracle.generate(seed, 14, "leases").render()
            for line in text.splitlines():
                if line.startswith("    ") and "=make(b" in line:
                    group = line.split("=make(b", 1)[1].split(",", 1)[0]
                    self.assertIn(f"const b{group}=buffer(1)", text)
                    self.assertTrue(text.rstrip().endswith(")"))
                    self.assertIn(f"print(tryClose(b{group}),tryClose(d{group}))", text.splitlines()[-1] + "\n" + text)


class EffectProfile(unittest.TestCase):
    def test_deterministic_and_balanced(self):
        for seed in range(100):
            text = oracle.generate(seed, 12, "effects").render()
            self.assertEqual(text, oracle.generate(seed, 12, "effects").render())
            self.assertEqual(text.count("{"), text.count("}"), text)

    def test_cleanup_actions_are_direct_calls(self):
        for seed in range(200):
            for line in oracle.generate(seed, 12, "effects").render().splitlines():
                head = line.strip()
                if head.startswith(("defer ", "errdefer ")):
                    action = head.split(" ", 1)[1]
                    self.assertRegex(action, r"^(print|note|boom)\(.*\)$", line)

    def test_optional_parameters_follow_required_ones(self):
        for seed in range(200):
            for line in oracle.generate(seed, 12, "effects").render().splitlines():
                if line.startswith("fn f"):
                    params, depth, start = [], 0, line.index("(") + 1
                    inner = line[start:line.rindex("):")]
                    current = ""
                    for ch in inner:
                        depth += ch == "("
                        depth -= ch == ")"
                        if ch == "," and depth == 0:
                            params.append(current)
                            current = ""
                        else:
                            current += ch
                    params.append(current)
                    seen_default = False
                    for p in params:
                        if "=" in p:
                            seen_default = True
                        else:
                            self.assertFalse(seen_default, line)


class ScalarProfile(unittest.TestCase):
    def test_deterministic_and_balanced(self):
        for seed in (1, 9, 77):
            text = oracle.generate(seed, 24, "scalar").render()
            self.assertEqual(text, oracle.generate(seed, 24, "scalar").render())
            self.assertEqual(text.count("{"), text.count("}"), text)

    def test_stays_inside_the_aarch64_subset(self):
        for seed in range(300):
            text = oracle.generate(seed, 24, "scalar").render()
            for banned in ('"', "try", "throw", "defer"):
                self.assertNotIn(banned, text, (seed, text))
            for line in text.splitlines():
                head = line.strip()
                if head.startswith("print(") and head.endswith(")"):
                    self.assertNotRegex(head, r"^print\(a\d+\)$", (seed, line))

    def test_general_still_has_exceptions_and_cleanup(self):
        texts = [oracle.generate(seed).render() for seed in range(100)]
        self.assertTrue(any("catch(e)" in t for t in texts))
        self.assertTrue(any("defer " in t for t in texts))


class Normalization(unittest.TestCase):
    def test_located_error(self):
        self.assertEqual(oracle.normalize(b"case.jx:3:9: i32 overflow\n"), (3, 9, "i32 overflow"))
        self.assertEqual(oracle.normalize(b"case.jx:3:9: i32 overflow\n", "message"), ("i32 overflow",))

    def test_self_hosted_error_keeps_only_the_message(self):
        self.assertEqual(oracle.normalize(b"jxb: m0:37: index out of bounds\n"), ("index out of bounds",))

    def test_empty_and_unlocated(self):
        self.assertEqual(oracle.normalize(b""), ())
        self.assertEqual(oracle.normalize(b"boom\n"), ("boom",))


class Classification(unittest.TestCase):
    class P:
        def __init__(self, code, out=b"", err=b""):
            self.returncode, self.stdout, self.stderr = code, out, err

    def test_runtime_kinds(self):
        self.assertEqual(oracle.runtime_outcome(None, "full").kind, "timeout")
        self.assertEqual(oracle.runtime_outcome(self.P(-11), "full").kind, "signal")
        self.assertEqual(oracle.runtime_outcome(self.P(139), "full").kind, "signal")
        self.assertEqual(oracle.runtime_outcome(self.P(1, err=b"x: Cannot allocate memory"), "full").kind, "resource")
        self.assertEqual(oracle.runtime_outcome(self.P(1, err=b"a.jx:1:2: m"), "full").error, (1, 2, "m"))

    def test_build_kinds(self):
        self.assertIsNone(oracle.build_outcome(self.P(0)))
        self.assertEqual(oracle.build_outcome(self.P(1, err=b"unsupported JX backend statement")).kind, "rejected")
        refusal = b"a.jx:3:1: JX backend: aarch64-linux: print individual fields or elements"
        self.assertEqual(oracle.build_outcome(self.P(1, err=refusal)).kind, "rejected")
        for text in (b"a.jx:1:9: nullable scalars require the VM or JX machine backend",
                     b"a.jx:9:24: JX backend: aarch64-linux: runtime service unavailable: directory"):
            self.assertEqual(oracle.build_outcome(self.P(1, err=text)).kind, "rejected", text)
        self.assertEqual(oracle.build_outcome(self.P(1, err=b"a.jx:3:5: unknown name 'f'")).kind, "build-error")
        self.assertEqual(oracle.build_outcome(self.P(101, err=b"thread panicked")).kind, "build-error")
        self.assertEqual(oracle.build_outcome(None).kind, "timeout")


class Comparison(unittest.TestCase):
    ref = Outcome("ok", 1, b"1\n2\n", (4, 2, "i32 overflow"))
    levels = {"elf": "full", "jxb": "message", "rust": "full"}

    def test_agreement_and_rejection_are_not_divergences(self):
        outcomes = {"elf": Outcome("ok", 1, b"1\n2\n", (4, 2, "i32 overflow")),
                    "jxb": Outcome("ok", 1, b"1\n2\n", ("i32 overflow",)),
                    "rust": Outcome("rejected", 1, detail="strict AOT cannot infer")}
        self.assertEqual(oracle.compare(self.ref, outcomes, self.levels), {})

    def test_each_aspect_is_reported(self):
        outcomes = {"elf": Outcome("ok", 0, b"1\n", ()), "jxb": Outcome("ok", 1, b"1\n2\n", ("index out of bounds",)),
                    "rust": Outcome("signal", -11, detail="signal 11")}
        found = oracle.compare(self.ref, outcomes, self.levels)
        self.assertEqual(found["elf"][0], "status+stdout+error")
        self.assertEqual(found["jxb"][0], "error")
        self.assertEqual(found["rust"][0], "signal")

    def test_static_rejection_of_the_vm_runtime_error(self):
        outcomes = {"elf": Outcome("build-error", 1, detail="case.jx:4:2: i32 overflow")}
        self.assertEqual(oracle.compare(self.ref, outcomes, self.levels), {})
        self.assertEqual(outcomes["elf"].kind, "early-error")

    def test_self_hosted_build_failure_counts_only_where_production_builds(self):
        unknown = "a.jx:6:5: unknown name 'yieldNow'"
        outcomes = {"elf": Outcome("rejected", 1, detail="a.jx:6:5: unknown function 'yieldNow' in strict AOT"),
                    "jxb": Outcome("build-error", 1, detail=unknown)}
        self.assertEqual(oracle.compare(self.ref, outcomes, self.levels), {})
        self.assertEqual(outcomes["jxb"].kind, "rejected")
        outcomes = {"elf": Outcome("ok", 1, b"1\n2\n", (4, 2, "i32 overflow")),
                    "jxb": Outcome("build-error", 1, detail=unknown)}
        self.assertEqual(oracle.compare(self.ref, outcomes, self.levels)["jxb"][0], "build-error")

    def test_control_backend_is_caught(self):
        vm = FakeVM(Outcome("ok", 0, b"1\n2\n"))
        control = oracle.Control(vm)
        found = oracle.compare(vm.outcome, {"control": control.run("case.jx", ".")}, {"control": "full"})
        self.assertEqual(found["control"][0], "stdout")


class Corpus(unittest.TestCase):
    def test_directories_expand_to_their_programs_and_files_stay(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("b.jx", "a.jx", "notes.txt"):
                (root / name).write_text("")
            (root / "sub").mkdir()
            (root / "sub" / "c.jx").write_text("")
            found = oracle.corpus_files([root, root / "sub" / "c.jx"])
            self.assertEqual([(r, f.name) for r, f in found],
                             [(root.resolve(), "a.jx"), (root.resolve(), "b.jx"), ((root / "sub").resolve(), "c.jx")])

    def test_build_products_stay_out_of_the_program_directory(self):
        command = oracle.Command("t", [["/bin/sh", "-c", "echo built > {out}"]], ["/bin/cat", "{out}"])
        with tempfile.TemporaryDirectory() as cwd, tempfile.TemporaryDirectory() as products:
            outcome = command.run("case.jx", cwd, products)
            self.assertEqual((outcome.kind, outcome.stdout), ("ok", b"built\n"))
            self.assertEqual(os.listdir(cwd), [])
            self.assertEqual(os.listdir(products), ["t.0"])


class Shrinking(unittest.TestCase):
    def test_keeps_only_what_the_predicate_needs(self):
        keep = Node("print(42)")
        program = Program([Node("fn f():i32 {", [Node("return 1")])],
                          [Node("print(1)"), Node("if true {", [Node("print(2)"), keep], [Node("print(3)")]),
                           Node("print(4)")])
        small = oracle.shrink(program, lambda text: "print(42)" in text).render()
        self.assertEqual(small, "if true {\n    print(42)\n} else {\n}\n")

    def test_respects_the_attempt_limit(self):
        program = Program([], [Node(f"print({i})") for i in range(50)])
        oracle.shrink(program, lambda text: False, limit=10)
        self.assertEqual(len(program.main), 50)


def built_jx():
    """JX_ORACLE_JX, else a debug or release build no older than the Rust sources."""
    if os.environ.get("JX_ORACLE_JX"):
        return Path(os.environ["JX_ORACLE_JX"]).resolve()
    newest = max(p.stat().st_mtime for p in (oracle.ROOT / "src").rglob("*.rs"))
    for candidate in (oracle.ROOT / "target/debug/jx", oracle.JX):
        if candidate.is_file() and candidate.stat().st_mtime >= newest:
            return candidate.resolve()
    return None


@unittest.skipUnless(built_jx(), "no built jx")
class Smoke(unittest.TestCase):
    """A few seeds of each profile on VM, JIT, ELF and the C export. Any divergence fails."""

    def test_profiles_agree_with_the_vm(self):
        jx = built_jx()
        vm = oracle.VM(jx)
        chosen = oracle.backends(jx, cc=shutil.which("cc"))
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            for profile, budget in (("general", 24), ("leases", 14), ("effects", 12), ("scalar", 24), ("structs", 30), ("classes", 30)):
                for seed in range(1, 13):
                    row = oracle.run_seed(seed, vm, chosen, out, out, budget, False, profile)
                    self.assertEqual(row["result"], "match", (profile, row))
                    if profile in ("structs", "classes") and "c" in row["kinds"]:
                        self.assertEqual(row["kinds"]["c"], "ok", row)

    def test_examples_that_list_their_directory_or_print_usage(self):
        jx = built_jx()
        vm = oracle.VM(jx)
        chosen = oracle.backends(jx)
        root = oracle.ROOT / "examples"
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("directory_count.jx", "json_mean.jx"):
                row = oracle.run_file(root, root / name, vm, chosen, Path(tmp), Path(tmp))
                self.assertEqual(row["result"], "match", row)

    @unittest.skipUnless(shutil.which("qemu-aarch64"), "no qemu-aarch64")
    def test_scalar_runs_on_aarch64(self):
        jx = built_jx()
        vm = oracle.VM(jx)
        chosen = [b for b in oracle.backends(jx, qemu=shutil.which("qemu-aarch64")) if b.name == "aarch64"]
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            for seed in range(1, 13):
                row = oracle.run_seed(seed, vm, chosen, out, out, 24, False, "scalar")
                self.assertEqual(row["kinds"], {"aarch64": "ok"}, row)


if __name__ == "__main__":
    unittest.main()
