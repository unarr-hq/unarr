# RAR archives

Small archives made with RAR itself, for the tests of the extraction
(`crates/unarr-core/src/extract/tests.rs`). They are copied unchanged from the
test fixtures of [rars](https://github.com/bitplane/rars)
(`crates/rars/tests/fixtures/`), which made them of synthetic text and noise
and releases them under the Apache License 2.0. The other archives of those
tests are made by the tests.

| File | Content |
|------|---------|
| `compressed_text_rar300.rar` | RAR4, one file |
| `solid_simple_rar300.rar` | RAR4, solid, two files |
| `multivol_oldnaming_rar300.rar`, `.r00` | RAR4, one file in two volumes, the old names |
| `multivol_newnaming_rar300.part01.rar`, `.part02.rar` | RAR4, one file in two volumes, the new names |
| `rar4_password.rar` | RAR4, one file, the password is `password` |
| `stored.rar` | RAR5, one file |
| `solid.rar` | RAR5, solid, two files |
| `multivol.part1.rar` to `.part3.rar` | RAR5, one file in three volumes |
| `password_aes.rar` | RAR5, one file, the password is `password` |
