import json
import subprocess
import unittest

from check import check_dependencies


class DependencyTests(unittest.TestCase):
    def setUp(self):
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
        )
        self.packages = {p["name"]: p for p in json.loads(metadata)["packages"]}

    def test_current_aliases_and_dev_dependencies(self):
        check_dependencies(self.packages)

    def test_forbidden_edges(self):
        for source, target, kind, extra in [
            ("smart-glasses-core", "smart-glasses-even-protocol", None, {"path": "local"}),
            ("smart-glasses-even-protocol", "smart-glasses-even-session", "build", {"path": "local"}),
            ("g2-simulator", "smart-glasses-even", None, {"path": "local", "optional": True}),
            ("g2-simulator", "serde", None, {}),
        ]:
            with self.subTest(source=source, target=target):
                dependencies = self.packages[source]["dependencies"]
                dependencies.append({"name": target, "kind": kind, **extra})
                with self.assertRaisesRegex(SystemExit, f"{source} -> {target}"):
                    check_dependencies(self.packages)
                dependencies.pop()


if __name__ == "__main__":
    unittest.main()
