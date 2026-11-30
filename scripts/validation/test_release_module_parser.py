"""Parse real ES syntax without loading any module in the requested UI."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
PARSER = ROOT / "scripts/validation/release_module_graph.mjs"
NODE = shutil.which("node")


@unittest.skipUnless(NODE, "Node is required for the ES module parser")
class ModuleSyntaxTests(unittest.TestCase):
    def parse(self, rows, path=PARSER):
        env = {key: value for key, value in os.environ.items() if key not in
               ("NODE_OPTIONS", "NODE_PATH", "NODE_V8_COVERAGE", "NODE_COMPILE_CACHE")}
        return subprocess.run([NODE, "--disallow-code-generation-from-strings", str(path)],
                              input=json.dumps(rows), text=True, encoding="utf-8", errors="strict", capture_output=True,
                              env=env, timeout=20)

    def test_static_dynamic_template_and_regexp_edges_are_complete_and_inert(self):
        text = """
          throw new Error('module source must never run');
          const ignored = `ordinary import('./fake.js') text`;
          const commentMarker = /[//]/; import './root.js';
          export {child} from './child.js';
          const nested = `${true ? `${await import('./nested.js')}` : ''}`;
          const noSubstitution = import(`./plain.js`);
          const attr = import('./with.js', {with: { type: 'json' }});
          const relative = import.meta.url;
          const method = { import(x) {return x;} }; method.import('./non-module.js');
          // export * from './comment.js';
        """
        got = self.parse([["assets/root.js", text], ["index.html#inline-1", "import './entry.js';"]])
        self.assertEqual(got.returncode, 0, got.stderr)
        self.assertEqual(json.loads(got.stdout), [["assets/root.js", ["./root.js", "./child.js", "./nested.js",
            "./plain.js", "./with.js"]], ["index.html#inline-1", ["./entry.js"]]])

    def test_computed_or_escaped_imports_abort_without_a_partial_graph(self):
        for source in ("import('./'+path)", "const x = `${import(`./${id}.js`)}`", r"import './\u0061.js'", r"import('./a\x2ejs')"):
            with self.subTest(source=source):
                result = self.parse([["good", "import './ok.js'"], ["bad", source]])
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn("bad:", result.stderr)

    def test_parser_digest_is_verified_before_loading_the_vendored_implementation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            helper = root / "scripts/validation/release_module_graph.mjs"
            helper.parent.mkdir(parents=True)
            shutil.copyfile(PARSER, helper)
            vendor = root / "scripts/vendor/es-module-lexer/lexer.mjs"
            vendor.parent.mkdir(parents=True)
            vendor.write_text("throw new Error('this changed parser must not load');", encoding="utf-8")
            result = self.parse([["index", ""]], helper)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("SHA-256 mismatch", result.stderr)
            self.assertNotIn("must not load", result.stderr)


if __name__ == "__main__":
    unittest.main()
