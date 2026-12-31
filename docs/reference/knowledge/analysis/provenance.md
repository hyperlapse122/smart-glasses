# Research provenance and publication status

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/analysis/provenance.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

This inventory records origins and unresolved questions. It is not a legal opinion
or a determination that a derived file can be redistributed.

| Material | Origin and process | Disposition in the upstream snapshot |
| --- | --- | --- |
| Protocol documents and observations | Project research using app analysis, firmware analysis, public references and some emulator experiments. See the evidence links within each document. | Retained. Individual conclusions have different confidence and hardware coverage. |
| `specs/proto/proto_schema_raw.json` and `proto_enums.json` | Generated from analysis of the official 2.5.1 app. | Tracked since 2026-12-30 by decision of the repository owner, with `wire.json` built from them. They describe message names, field numbers and types and contain no app code. Redistribution rights remain unverified. |
| `specs/proto/dev_config_schema.txt` and `g2_setting_schema.txt` | Human-readable schema dumps derived from official app analysis. | Supply locally for optional research. Rights remain unverified. |
| `specs/app/*.json` | Endpoint catalog and method observations derived from official app 2.5.0 output. The OpenAPI file is generated from these observations and manual evidence. | Supply locally for optional research. Rights remain unverified. These describe observations, not an authorized service contract. |
| `specs/firmware/g2-hey-even.json` | Extracted firmware metadata, keywords and markers, as described in `specs/firmware/README.md`. | Supply locally for optional research. Rights remain unverified. |
| Firmware metadata files | URLs, versions, sizes and hashes pinned from the documented archive and official CDN. Copied descriptive release notes were removed from metadata. | Original binaries stay outside the repository. Review the descriptive notes before publication. |
| Decompiled native libraries and analysis logs | Local analysis of native libraries. | Keep all output outside the checkout. |
| Tools | Project analysis scripts operate on user-supplied local inputs. Tool provenance is listed in `reference/external-repos.md`. | Retained. Raw outputs must remain outside the repository. |

Test vectors, generated code and dependencies outside `knowledge/` require their
own file-level review. This inventory does not certify the remaining repository or
its Git history for public release.

See the [import map](../../import-map.tsv) for the disposition of these inputs in this repository.
