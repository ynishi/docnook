# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `docnook::model`: the glossary and the rules of the model, moved out of the
  crate documentation's front page into a module of their own.
- `shelf/`: requirements, and the links from each to the rule of the model that
  meets it and to the tests that show the rule holds, declared for `whyshelf`.
- `just shelf`, a step of `just check` that fails on a hole in the shelf, on a
  judgement that no longer holds and on a document nobody has judged;
  `just shelf-install` installs the tool it runs, and `just shelf-judge` records
  a judgement.
