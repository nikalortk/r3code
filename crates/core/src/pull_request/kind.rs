//! Which changed files are tests, by the names that languages and tools have for them.

use std::sync::LazyLock;

use regex_lite::Regex;

/// Files that tools write. These are no tests, even next to them.
const GENERATED: &[&str] = &[
    r"(?i)(^zz_generated\.|\.generated\.|\.gen\.|\.(g|freezed)\.dart$|\.designer\.(cs|vb)$|\.g(\.i)?\.cs$)",
    r"(?i)(\.pb\.((gw|validate)\.)?go$|\.connect\.go$|_easyjson\.go$|\.sql\.go$|_templ\.go$|\.twirp\.go$)",
    r"(?i)(_generated\.(go|h|rs|swift|dart)$|\.(pb|grpc)\.swift$|\.pb(grpc|enum|json|server)?\.dart$)",
    r"(?i)(_pb2(_grpc)?\.pyi?$|_pb\.(js|ts|d\.ts|rb)$|\.pb-c\.[ch]$|\.pb\.(cc|h)$|\.min\.(js|css)$)",
    r"(?i)\.([cm]?js|jsx|d\.[cm]?ts|css)\.map$",
    r"^wire_gen\.go$",
];

const LOCK_FILES: &[&str] = &[
    ".terraform.lock.hcl",
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "go.work.sum",
    "gradle.lockfile",
    "gradlew",
    "gradlew.bat",
    "mix.lock",
    "module.bazel.lock",
    "mvnw",
    "mvnw.cmd",
    "next-env.d.ts",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "package.resolved",
    "packages.lock.json",
    "pdm.lock",
    "pipfile.lock",
    "pixi.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "worker-configuration.d.ts",
    "yarn.lock",
];

/// Names of tests, and of what stands in for other things in them.
const NAMES: &[&str] = &[
    r"(?i)(\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$|_(mocks?|fakes?)\.go$)",
    // `Order.Approved.cs` is a part of a class.
    r"\.(approved|verified)\.(cs|csv|html|json|md|sql|txt|xml|ya?ml)$",
    // `MockClock.ts` stands in for a clock, `Mockup.ts` for nothing.
    r"^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)",
    r"(?i)((^|[._-])test[-_]?fixtures?|\.testkit)\.([cm]?[jt]s|[jt]sx)$",
    r"TestFixtures?\.([cm]?[jt]s|[jt]sx)$",
    r"(?i)(\.(test|spec|e2e|eval|stories)\.[^.]+$|\.(test|spec)-d\.[cm]?[jt]sx?$|\.(cy|story)\.[cm]?[jt]sx?$)",
    r"(?i)(_tests?\.[^.]+$|^test_.+\.py$|^tests\.(py|rs)$|\.tftest\.(hcl|json)$|^conftest\.py$)",
    r"(?i)(^(vitest|jest)\.setup\.[^.]+$|^setupTests\.[cm]?[jt]sx?$|\.bats$|\.feature$|\.robot$|\.tests\.ps1$)",
    // `FooTest.java` is a test, `Latest.java` is not.
    r"((Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|fs|vb|php|swift|m)|Tests?\.mm)$",
    r"(?i)^(test|spec)\.([cm]?[jt]s|[jt]sx)$",
    r"(?i)_unittests?\.(cc|cpp|cxx|mm|h|hpp)$",
];

/// The same for whole paths.
const PATHS: &[&str] = &[
    r"(^|/)src/[a-z]\w*Test/((assets|groovy|java|kotlin|res|resources|scala)/|AndroidManifest\.xml$)",
    r"[^/]Tests/.*\.(swift|mm?|h|plist)$",
    // `Shop.Api.IntegrationTests/`
    r"\.([A-Z][A-Za-z0-9]*)?Tests?/",
    r"(?i)\.(test|spec)\.[cm]?[jt]sx?-snapshots/",
    r"(^|/)(?i:unittests)/.*\.(?i:cc|cpp|cxx|mm|h|hpp)$",
    r"(^|/)(?i:ut|ft|unittests|localtests)_[^/]*/(.*/)?[^/]*Tests?\.(cc|cpp|cxx)$",
];

const FOLDERS: &[&str] = &[
    "__fixtures__",
    "__mocks__",
    "__snapshots__",
    "fakes",
    "fixture",
    "fixtures",
    "mock",
    "mocks",
    "stubs",
    "testdata",
    "testfixtures",
    "__tests__",
    "__test__",
    "cypress",
    "e2e",
    "evals",
    "test",
    "tests",
];

/// `user_spec.rb` is a test, and so is what is in a folder for them, but prose is a specification.
const PROSE: &[&str] = &[".md", ".mdx", ".markdown", ".rst", ".adoc"];

fn compiled(patterns: &[&str]) -> Vec<Regex> {
    patterns.iter().filter_map(|pattern| Regex::new(pattern).ok()).collect()
}

/// Whether a file tests the code, or helps to.
pub fn is_test(path: &str) -> bool {
    static MADE: LazyLock<Vec<Regex>> = LazyLock::new(|| compiled(GENERATED));
    static NAMED: LazyLock<Vec<Regex>> = LazyLock::new(|| compiled(NAMES));
    static PLACED: LazyLock<Vec<Regex>> = LazyLock::new(|| compiled(PATHS));
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let lower = name.to_lowercase();
    let is_in = |known: &[&str]| folders.split('/').any(|folder| known.contains(&&*folder.to_lowercase()));
    let fits = |patterns: &[Regex], text: &str| patterns.iter().any(|pattern| pattern.is_match(text));
    if LOCK_FILES.contains(&&*lower) || fits(&MADE, name) || is_in(&["__generated__", "_generated", "generated"]) {
        return false;
    }
    let is_prose = PROSE.iter().any(|ending| lower.ends_with(ending));
    let is_spec = lower.rsplit_once('.').is_some_and(|(stem, ending)| stem.ends_with("_spec") && ending != "txt");
    fits(&NAMED, name) || is_in(FOLDERS) || (!is_prose && (is_spec || is_in(&["spec", "specs"]))) || fits(&PLACED, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_is_valid() {
        for patterns in [GENERATED, NAMES, PATHS] {
            assert_eq!(compiled(patterns).len(), patterns.len());
        }
    }

    #[test]
    fn tests_are_known_by_their_names_and_folders() {
        let tests = [
            "crates/atlas/tests/cache.rs",
            "web/src/Map.test.tsx",
            "app/FooTest.java",
            "spec/models/user.rb",
            "models/user_spec.rb",
            "src/__mocks__/clock.ts",
            "MockClock.ts",
            "src/androidTest/kotlin/Map.kt",
            "Shop.Api.IntegrationTests/Cart.cs",
            "ShopUITests/Cart.swift",
            "tests.rs",
            "net/cache_unittest.cc",
        ];
        assert_eq!(tests.into_iter().filter(|path| !is_test(path)).collect::<Vec<_>>(), [""; 0]);
    }

    #[test]
    fn other_files_are_not_tests() {
        let others = [
            "src/latest.rs",
            "Latest.java",
            "Mockup.ts",
            "docs/API_SPEC.md",
            ".kiro/specs/login/requirements.md",
            "tests/fixtures/Cargo.lock",
            "src/contest.ts",
            "src/main.rs",
        ];
        assert_eq!(others.into_iter().filter(|path| is_test(path)).collect::<Vec<_>>(), [""; 0]);
    }
}
