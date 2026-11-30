from pathlib import Path
import tempfile
import unittest

from release_artifacts import ArtifactError, javascript_imports, validate_module_graph


class ModuleGraph(unittest.TestCase):
    def test_html_roots_inline_modules_and_preloads_belong_to_inventory(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root/'assets').mkdir()
            (root/'assets/one.js').write_text('export const x = 1;')
            html = root/'index.html'
            files = ['index.html', 'assets/one.js']
            html.write_text('<script type src="./assets/one.js"></script><link rel><script type="module">import "./assets/one.js";</script>')
            graph = validate_module_graph(root, files)
            self.assertEqual(graph['index.html'], ['assets/one.js'])
            self.assertEqual(graph['index.html:inline:0'], ['assets/one.js'])
            for text in ('<script type="module" src="./assets/missing.js"></script>',
                         '<link rel="modulepreload" href="./assets/missing.js">',
                         '<script type="module">import "./assets/missing.js";</script>',
                         '<script type="module">import "./assets/one.js";',
                         '<base href="https://example.org/">',
                         '<script type="importmap">{}</script>',
                         '<script src="./assets/one.js" src="./assets/missing.js"></script>'):
                html.write_text(text)
                with self.subTest(html=text), self.assertRaises(ArtifactError):
                    validate_module_graph(root, files)

    def test_static_reexport_and_literal_dynamic_imports(self):
        code = '''// import 'missing-comment.js';
        const s = "import 'missing-string.js'";
        import {a, b as c} from './one.js';
        export * from './two.js';
        export {x} from './three.js';
        import('./four.js?version=1');
        const x = import.meta.url;'''
        self.assertEqual(javascript_imports(code), ['./one.js', './two.js', './three.js', './four.js?version=1'])

    def test_computed_or_escaped_dynamic_path_fails_closed(self):
        for code in ["import(name)", "import('./'+name)", "import(`./${name}.js`)", r"import './\x61.js'"]:
            with self.subTest(code=code), self.assertRaises(ArtifactError):
                javascript_imports(code)

    def test_missing_transitive_module_even_when_entry_is_declared(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root/'assets').mkdir()
            (root/'assets/one.js').write_text("export * from './two.js';")
            (root/'assets/two.js').write_text("import './missing.js';")
            with self.assertRaisesRegex(ArtifactError, 'missing.js'):
                validate_module_graph(root, ['assets/one.js', 'assets/two.js'])

    def test_graph_allows_cycles_and_rejects_external_or_escape(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root/'assets').mkdir()
            one = root/'assets/one.js'
            two = root/'assets/two.js'
            one.write_text("import './two.js';")
            two.write_text("import './one.js#named';")
            files = ['assets/one.js', 'assets/two.js']
            self.assertEqual(validate_module_graph(root, files)['assets/two.js'], ['assets/one.js'])
            for path in ['../../outside.js', 'https://example.org/x.js', 'three', './%74wo.js']:
                one.write_text('import '+repr(path)+';')
                with self.subTest(path=path), self.assertRaises(ArtifactError):
                    validate_module_graph(root, files)


if __name__ == '__main__':
    unittest.main()
