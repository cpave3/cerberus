# Profiles select checks by tag, not by enumerated ID

Profiles use `tags.include` and `tags.exclude` to select which checks belong to them. Explicit `checks: [id1, id2]` enumeration remains as an escape hatch, but the canonical config style is tag-driven.

Selection rule: a check matches the profile iff (it has every tag in `include` OR `include` is empty) AND (it has no tag in `exclude`). `include_profiles` unions resolved check sets. `additional_checks` and `excluded_checks` are one-off escape hatches.

Motivation: tag-driven selection is the only way to honor the "adding a new language is config-only" success criterion. With enumerated profile lists, adding Kotlin means editing every profile to add `kotlin-lint`, `kotlin-build`, etc. With tag-driven, the new check declares `tags: [lint, build, kotlin]` and automatically lands in `standard`, `full`, `pre-commit` based on each profile's tag selector.

Well-known tags documented as conventions (not enforced): `lint`, `build`, `test`, `fast`, `slow`, `unit`, `integration`, `e2e`, plus language tags (`typescript`, `rust`, `go`, `csharp`, `php`).
