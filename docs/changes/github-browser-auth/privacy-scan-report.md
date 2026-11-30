# Privacy scan report

## Scope and method

Offline, read-only inspection of the requested project, followed by creation of this report only. No network operations, remediation, index updates, checkout, or Git ref/object changes were performed. Locators are opaque repo-relative path aliases; object and administrative locators are opaque as well. Numbers are assigned within this report and do not reveal names or content. Line numbers refer to the inspected content; binary, archive, decoded stream, and schema-only line numbers are approximate or refer to their inspected representation. Findings are indicators, not verified exposure or valid credentials.

## Coverage counts

- binary-like items inspected: 30
- content bytes inspected: [redacted identifier]
- content items inspected: 143
- hidden files inspected: 4
- ignored index paths: 11
- ignored-working-tree files inspected: 11
- index entries: 43
- index stage 0 entries: 43
- local objects enumerated: 73
- local objects inspected: 73
- objects reachable from refs or reflogs: 73
- other local objects: 0
- reflog records: 5
- refs: 2
- refs reflogs and worktree metadata files inspected: 5
- repository administrative files inspected: 4
- special configuration files inspected: 2
- stash entries: 0
- tracked index paths: 43
- tracked-working-tree files inspected: 43
- untracked index paths: 7
- untracked-working-tree files inspected: 7
- working-tree entries encountered: 61
- Local Git objects, blob: 49
- Local Git objects, commit: 2
- Local Git objects, tree: 22
- Special configuration schema object fields: 6

## Sanitized findings

Each entry is category | surface | opaque repo-relative locator:line. Duplicate matches in the same category, surface and line are collapsed. No matching content is included.

- email address | git-local-metadata | <[redacted identifier]>:L7
- email address | git-logs | <[redacted identifier]>:L1
- email address | git-logs | <[redacted identifier]>:L2
- email address | git-logs | <[redacted identifier]>:L1
- email address | git-logs | <[redacted identifier]>:L2
- email address | git-logs | <[redacted identifier]>:L1
- email address | git-object-blob | <[redacted identifier]>:L41
- email address | git-object-blob | <[redacted identifier]>:L37
- email address | git-object-blob | <[redacted identifier]>:L41
- email address | git-object-blob | <[redacted identifier]>:L19
- credential-like assignment | git-object-blob | <[redacted identifier]>:L3
- email address | git-object-blob | <[redacted identifier]>:L152
- email address | git-object-blob | <[redacted identifier]>:L235
- email address | git-object-blob | <[redacted identifier]>:L19
- email address | git-object-blob | <[redacted identifier]>:L92
- email address | git-object-blob | <[redacted identifier]>:L100
- credential-like assignment | git-object-blob | <[redacted identifier]>:L456
- credential-like assignment | git-object-blob | <[redacted identifier]>:L466
- credential-like assignment | git-object-blob | <[redacted identifier]>:L591
- email address | git-object-blob | <[redacted identifier]>:L92
- email address | git-object-blob | <[redacted identifier]>:L100
- credential-like assignment | git-object-blob | <[redacted identifier]>:L468
- credential-like assignment | git-object-blob | <[redacted identifier]>:L478
- credential-like assignment | git-object-blob | <[redacted identifier]>:L609
- Git identity metadata | git-object-commit-or-tag | <[redacted identifier]>:L2
- email address | git-object-commit-or-tag | <[redacted identifier]>:L2
- Git identity metadata | git-object-commit-or-tag | <[redacted identifier]>:L3
- email address | git-object-commit-or-tag | <[redacted identifier]>:L3
- Git identity metadata | git-object-commit-or-tag | <[redacted identifier]>:L3
- email address | git-object-commit-or-tag | <[redacted identifier]>:L3
- Git identity metadata | git-object-commit-or-tag | <[redacted identifier]>:L4
- email address | git-object-commit-or-tag | <[redacted identifier]>:L4
- email address | ignored-working-tree | <[redacted identifier]>:L18
- credential-like assignment | ignored-working-tree | <[redacted identifier]>:L34
- email address | ignored-working-tree | <[redacted identifier]>:L31
- email address | ignored-working-tree | <[redacted identifier]>:L45
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L3
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L431
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L434
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L498
- email address | tracked-working-tree | <[redacted identifier]>:L101
- email address | tracked-working-tree | <[redacted identifier]>:L109
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L477
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L619
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L813
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L908
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L918
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L930
- email address | tracked-working-tree | <[redacted identifier]>:L19
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L69
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L150
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L218
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L280
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L342
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L349
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L353
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L379
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L395
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L400
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L38
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L220
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L239
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L260
- email address | tracked-working-tree | <[redacted identifier]>:L267
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L279
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L281
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L298
- email address | tracked-working-tree | <[redacted identifier]>:L303
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L330
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L344
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L358
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L366
- email address | tracked-working-tree | <[redacted identifier]>:L388
- credential-like assignment | tracked-working-tree | <[redacted identifier]>:L396
- email address | tracked-working-tree | <[redacted identifier]>:L405
- email address | tracked-working-tree | <[redacted identifier]>:L495
- email address | tracked-working-tree | <[redacted identifier]>:L563
- email address | tracked-working-tree | <[redacted identifier]>:L41
- email address | tracked-working-tree | <[redacted identifier]>:L41

## Tracked personal-data indicators with repo-relative locators

These working-tree indicators are listed separately to retain a relative line locator. Generic path components are shown; other components are consistently redacted. Matches may be examples or other false positives.

- email address | tracked-working-tree | <component-002>/<component-003>/<component-004>:L41
- email address | tracked-working-tree | <component-005>:L101
- email address | tracked-working-tree | <component-005>:L109
- email address | tracked-working-tree | <component-006>:L19
- email address | tracked-working-tree | <component-007>:L267
- email address | tracked-working-tree | <component-007>:L303
- email address | tracked-working-tree | <component-007>:L388
- email address | tracked-working-tree | <component-007>:L405
- email address | tracked-working-tree | <component-007>:L495
- email address | tracked-working-tree | <component-007>:L563
- email address | tracked-working-tree | docs/<component-001>/<component-002>/<component-003>/<component-004>:L41

## Coverage gaps and limitations

- Pattern-based detection covers common email, credential, personal-name field, phone, postal address and IP indicators; it cannot reliably identify all people, account identifiers, proprietary formats, or every credential. Matches may be examples, fixtures, hashes or other false positives.
- All locally listed Git objects were considered, including objects outside refs and reflogs; Git object contents and local refs/reflogs/stash records were inspected independently. Reachability counts are relative to refs/reflogs and are not a formal proof of exposure or the existence of deleted remote history. Missing, pruned, inaccessible, remote-only, or promised-but-not-local history cannot be inspected.
- Binary content was searched as raw/decoded text. ZIP, TAR, gzip, bzip2 and xz members were inspected in memory subject to limits; paths and links inside archives were not followed or extracted. Other formats, encrypted members and unsupported encodings may conceal content. Archive member paths are not disclosed.
- PNG text and readable PDF streams received limited additional inspection. No OCR, speech transcription, image visual review, comprehensive EXIF/media metadata parsing, PDF semantic extraction, or forensic recovery was available. Binary line numbers are approximate.
- Files and Git objects over 64 MiB were skipped; archive members/decoded streams over 16 MiB, archives exceeding 2,000 entries or 128 MiB extracted data, and nesting deeper than two levels were limited. Symlinks were not followed.
- Special configuration files were parsed in memory for schema and sensitive/personal field categories only; no field values are recorded. The scan does not verify whether a detected value is live or whether it is public.
- The report itself was created after the audit and was not part of the scanned inventory. Opaque locators avoid disclosing path identities; correlate them only using an independently authorized local re-scan.

No additional operational gaps were observed within the stated limitations.

## Remediation

None performed; this is an audit-only report.

## Coordinator privacy rescan (Nov 21, 2026)

Read-only local rescan following the approved round-5 design. No network, fetch, live GitHub access, credential validation, ref/index/config/history mutation, or symlink-target traversal was performed. The scanner checked credential-shaped indicators locally; it did not test whether any credential is active.

### Coverage inventory

| Surface | Items enumerated | Text items scanned | Symlinks skipped | Binary/unreadable items |
|---|---:|---:|---:|---:|
| Tracked working tree files | 43 | 43 | 0 | 0 |
| Untracked working tree files | 10 | 10 | 0 | 0 |
| Ignored working tree files | 14 | 4 | 0 | 10 |
| Index entries | 43 (regular blobs submitted: 43; symlink entries skipped: 0; submodule gitlinks: 0) | 43 | 0 | 0 |
| Local history objects | 73 total (blobs 49, commits 2, trees 22, tags 0) | 51 object contents | n/a | 0 |
| Local refs / reflogs | 2 refs / 5 reflog records | names and messages inspected | n/a | 0 |
| Repository metadata files | 24 enumerated; 19 text-scanned | 19 | 0 | 0 |

Protected Git metadata/index/ref/reflog/object inventory snapshot: unchanged. The report file is the only intended write.

### Credential-indicator classifications

?Real exposure? means a credential-shaped literal was found locally; validity/activity was not checked. ?False positive? is limited to explicit placeholder/masked/environment-reference syntax. Test/mock/example context alone is not treated as proof of safety; ambiguous candidates are ?Needs verification.? No match text or credential value is included.

| Surface | Classification | Indicator category | Count | Safe location(s) |
|---|---|---|---:|---|
| history-objects | needs-verification | generic-secret-assignment | 5 | app.js:3; server.py:456; server.py:466; server.py:468; server.py:478 |
| history-objects | real-exposure | generic-secret-assignment | 2 | server.py:591; server.py:609 |
| index | needs-verification | generic-secret-assignment | 3 | app.js:3; server.py:468; server.py:478 |
| index | real-exposure | generic-secret-assignment | 1 | server.py:609 |
| tracked | needs-verification | generic-secret-assignment | 12 | app.js:3; gui.py:131; server.py:1264; server.py:1267; server.py:485; server.py:742; server.py:761; test_server.py:249; test_server.py:268; test_server.py:346; test_server.py:379; test_server.py:886 |
| tracked | real-exposure | generic-secret-assignment | 1 | server.py:1418 |

### Unsupported media/archive and inspection gaps

No recognized extension-based archive/media type was enumerated. The ignored set contains 10 binary/UTF-16 items with no recognized signature; these were not classified as clean and may include unsupported media/archive formats. Their subtype is unknown.

| Unsupported type family | Count |
|---|---:|
| Recognized archive formats | 0 |
| Recognized media/document formats | 0 |
| Unclassified binary/UTF-16 (ignored; subtype unknown) | 10 |

| Surface | Gap type | Count |
|---|---|---:|
| ignored | binary-or-utf16 | 10 |
| ignored | binary-skipped | 10 |

History completeness: shallow repository=not detected locally; partial/promisor configuration=not detected locally; alternate object stores=0. All locally available objects were enumerated. Remote/unfetched history completeness cannot be verified without network access; linked worktree indexes not covered=0; submodule metadata trees not traversed=0; index submodule gitlinks=0; LFS pointer files found in working tree=0. No LFS payload or submodule fetch was attempted.

### Pattern-scanner limitations

This local pattern scan is not a proof of absence: it can miss encoded, split, encrypted, transformed, non-text, unsupported archive/media, external LFS/submodule, or unrecognized-provider credentials; it may flag benign strings. Text lines were checked for known token shapes, private-key markers, bearer/JWT/SAS-like forms, URL user-info credentials, and generic secret assignments. File names and credential values were never included in the report; unsafe path components are redacted.

Post-write verification: protected Git surfaces unchanged; only report file changed in Git status.
