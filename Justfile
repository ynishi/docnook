
# `check` is the definition of green. CI runs it and nothing else, so a gate
# added here is picked up there without a second edit. Installing a tool the
# gates need is part of providing the machine, and a recipe does it
# (`shelf-install`), so the version is written here and nowhere else.

set shell := ["bash", "-euo", "pipefail", "-c"]

# The version of whyshelf the `shelf` gate runs with.
whyshelf_version := "0.2.0"

default:
    @just --list

# Everything a change owes before it is handed over.
check: rust-fmt-check rust-clippy rust-test rust-doc deny shelf

rust-fmt-check:
    cargo fmt --all -- --check

rust-clippy:
    cargo clippy --workspace --all-targets -- -D warnings

rust-test:
    cargo test --workspace

# The rustdoc is the documentation, so a warning in it (a broken link) fails.
rust-doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

deny:
    cargo deny check

# The contract of the Location port, run by the GCS adapter against an emulator of
# the JSON API of Google Cloud Storage. `DOCNOOK_TEST_GCS_ENDPOINT` names the
# emulator, such as http://localhost:4443; without it the tests print that they
# skipped and pass, and `check` runs them that way. With docker, locally:
#   docker run -d -p 4443:4443 fsouza/fake-gcs-server:1.56.1 -scheme http -public-host localhost:4443
#   DOCNOOK_TEST_GCS_ENDPOINT=http://localhost:4443 just test-gcs
test-gcs:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -z "${DOCNOOK_TEST_GCS_ENDPOINT:-}" ]; then
        echo "test-gcs: DOCNOOK_TEST_GCS_ENDPOINT is not set; the tests skip" >&2
    fi
    cargo test -p docnook-store --lib gcs::emulator_tests -- --nocapture

# Builds the container image of `docnook-server`, the same one a deploy builds. It
# is not part of `check`: it would add minutes to CI.
image:
    docker build -t docnook-server .

# Installs the whyshelf the `shelf` gate needs, at the version this file names.
shelf-install:
    cargo install --locked whyshelf-cli@{{whyshelf_version}}

# The shelf (`shelf/`): the declaration and the documents are valid and cover
# what they declare to cover, no judgement has stopped holding, and every
# document has been judged. Needs `whyshelf` (`just shelf-install`) and `jq`.
# Quiet on success; the output of the step that failed is shown.
shelf: rust-doc
    #!/usr/bin/env bash
    set -euo pipefail
    want="whyshelf {{whyshelf_version}}"
    if ! command -v whyshelf >/dev/null 2>&1 || [ "$(whyshelf --version)" != "$want" ]; then
        echo "shelf: $want is needed; run 'just shelf-install'" >&2
        exit 1
    fi
    if ! command -v jq >/dev/null 2>&1; then
        echo "shelf: jq is needed; install it with your package manager" >&2
        exit 1
    fi
    if ! out="$(whyshelf check 2>&1)"; then
        echo "shelf: whyshelf check failed" >&2
        printf '%s\n' "$out" >&2
        exit 1
    fi
    if ! out="$(whyshelf stale --exit-code 2>&1)"; then
        echo "shelf: whyshelf stale found a judgement that no longer holds" >&2
        printf '%s\n' "$out" >&2
        exit 1
    fi
    if ! out="$(whyshelf status --standing pending)" \
        || ! printf '%s' "$out" | jq -e '.docs | type == "array" and length == 0' >/dev/null; then
        echo "shelf: documents nobody has judged" >&2
        printf '%s\n' "$out" >&2
        exit 1
    fi

# A judgement is written by a person who read the document, and recorded under
# that person's name: WHYSHELF_ACTOR.
[positional-arguments]
shelf-judge +args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -z "${WHYSHELF_ACTOR:-}" ]; then
        echo "shelf-judge: WHYSHELF_ACTOR is empty; set it to your GitHub handle" >&2
        exit 1
    fi
    whyshelf judge "$@"

# One worktree per issue, cut from a freshly fetched origin/main.
worktree-new type slug:
    git fetch origin
    git worktree add .worktrees/{{slug}} -b {{type}}/{{slug}} origin/main
    cd .worktrees/{{slug}} && just branch-check

# Refuses main, and a branch that does not contain origin/main.
branch-check:
    #!/usr/bin/env bash
    set -euo pipefail
    branch="$(git rev-parse --abbrev-ref HEAD)"
    if [ "$branch" = "main" ]; then
        echo "branch-check: on main; cut a branch with 'just worktree-new'" >&2
        exit 1
    fi
    if git rev-parse --verify --quiet origin/main >/dev/null; then
        git merge-base --is-ancestor origin/main HEAD || {
            echo "branch-check: $branch does not contain origin/main; rebase or recut" >&2
            exit 1
        }
    fi
    echo "branch-check: $branch ok"

# Commit messages on this branch carry no AI attribution (CONTRIBUTING.md).
commit-msg-check:
    #!/usr/bin/env bash
    set -euo pipefail
    range="origin/main..HEAD"
    git rev-parse --verify --quiet origin/main >/dev/null || range="HEAD"
    if git log --format=%B "$range" | grep -inE '^(co-authored-by|signed-off-by):|generated with'; then
        echo "commit-msg-check: attribution lines found in $range" >&2
        exit 1
    fi
    echo "commit-msg-check: $range ok"

# The gate before a hand-over: run it after the last commit, over the tree
# that is actually handed over.
pre-push: branch-check commit-msg-check check

