# Third-Party Notices

This file lists third-party assets bundled with Haruspex and the licenses they
are distributed under. The Haruspex source code itself is licensed separately,
under the **GNU General Public License v3.0 or later** — see `LICENSE` and the
License section of `README.md`.

## Application icon

The Haruspex logo, an aperture with a star at its centre, is the project's own
artwork. It is covered by the same licence as the rest of the source tree.

- `src-tauri/icons/source/haruspex-aperture-original.svg` is the artwork as
  first exported, kept unchanged.
- `src-tauri/icons/source/haruspex-aperture.svg` is the mark on its own,
  cropped to its edges.
- `src-tauri/icons/source/haruspex-icon.svg` puts it on the dark rounded tile
  used for the app icon and the favicon.
- `src-tauri/icons/master.png` is that tile rendered at 1024×1024, the source
  for every other file in `src-tauri/icons/`. Regenerate the set with:

```bash
npx tauri icon src-tauri/icons/master.png -o src-tauri/icons
```

Releases before 0.3.0 used an icon derived from a photograph of the Piacenza
Bronze Liver by Lokilech (CC BY-SA 3.0). No file in the tree uses it any more.

## Bundled runtimes

Haruspex bundles Node.js and `uv` so that MCP servers — third-party programs
published to npm and PyPI — can be installed and launched without asking the
user to install a toolchain. The pinned versions live in `NODE_VERSION` and
`UV_VERSION` at the repository root; `scripts/fetch-node.sh` and
`scripts/fetch-uv.sh` download them from the upstream releases unmodified.

| Component | Upstream                          | License                                                                                                                                                |
| --------- | --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Node.js   | <https://nodejs.org/>             | [MIT](https://github.com/nodejs/node/blob/main/LICENSE)                                                                                                |
| npm CLI   | <https://github.com/npm/cli>      | [Artistic License 2.0](https://github.com/npm/cli/blob/latest/LICENSE)                                                                                 |
| uv        | <https://github.com/astral-sh/uv> | [MIT](https://github.com/astral-sh/uv/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/astral-sh/uv/blob/main/LICENSE-APACHE), at your option |

The npm CLI ships inside the Node.js distribution but is licensed separately,
under the Artistic License 2.0 rather than Node's MIT. Node's own `LICENSE`
additionally covers the third-party components vendored into the Node
distribution (V8, libuv, OpenSSL, zlib and others).

Both license texts travel with the bundled runtime rather than only being
referenced here: `fetch-node.sh` copies Node's `LICENSE` to
`binaries/node-modules/node-LICENSE`, and npm's `LICENSE` is already inside its
own tree. Both are bundled as application resources.

Neither runtime is modified. `uv` provisions its own CPython on demand, so no
Python distribution is bundled with Haruspex.

## Bundled ffmpeg and melt

Haruspex bundles `ffmpeg` and `ffprobe` from [FFmpeg](https://ffmpeg.org/) and
`melt` from [MLT](https://www.mltframework.org/), with the libraries they
share. All are built from unmodified upstream sources, pinned in
`scripts/media-versions.sh` and `scripts/build-media.sh`, which is the complete
build recipe:

| Component                          | Upstream                                        | License                                                                                                                          |
| ---------------------------------- | ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| FFmpeg (libav*, ffmpeg, ffprobe)   | <https://github.com/FFmpeg/FFmpeg>              | [GPL v3 or later](https://www.gnu.org/licenses/gpl-3.0.html): built with `--enable-gpl --enable-version3`, no `--enable-nonfree` |
| x264                               | <https://code.videolan.org/videolan/x264>       | GPL v2 or later                                                                                                                  |
| LAME                               | <https://sourceforge.net/projects/lame/>        | LGPL v2 or later                                                                                                                 |
| dav1d                              | <https://code.videolan.org/videolan/dav1d>      | BSD 2-Clause                                                                                                                     |
| Opus                               | <https://opus-codec.org/>                       | BSD 3-Clause                                                                                                                     |
| libvpx                             | <https://chromium.googlesource.com/webm/libvpx> | BSD 3-Clause, with Google's VP8/VP9 patent grant                                                                                 |
| MLT (libmlt, melt and its modules) | <https://github.com/mltframework/mlt>           | LGPL v2.1 or later; the qt6, plusgpl and normalize modules are GPL                                                               |
| Qt 6 (qtbase, qtsvg)               | <https://download.qt.io/archive/qt/>            | LGPL v3                                                                                                                          |
| libxml2                            | <https://gitlab.gnome.org/GNOME/libxml2>        | MIT                                                                                                                              |

On Linux, libva, libdrm and libvpl (MIT) are linked in for hardware encoding.
Every component's licence text ships in `binaries/media/LICENSES/`, and each
`media-<tag>` release names its versions and sources.

## Bundled libraries

| Component      | Upstream                                         | License                                                                        |
| -------------- | ------------------------------------------------ | ------------------------------------------------------------------------------ |
| glTF Validator | <https://github.com/KhronosGroup/glTF-Validator> | [Apache-2.0](https://github.com/KhronosGroup/glTF-Validator/blob/main/LICENSE) |
| pdfmake        | <https://github.com/bpampuch/pdfmake>            | [MIT](https://github.com/bpampuch/pdfmake/blob/master/LICENSE)                 |
| Roboto (font)  | <https://github.com/googlefonts/roboto-2>        | [Apache-2.0](https://github.com/googlefonts/roboto-2/blob/main/LICENSE)        |

The 3D helper's checks (the `3d_model_checker_core` package's `glb/validate`) run the Khronos glTF
Validator, from the `gltf-validator` npm package, unmodified, in the app's
webview. It is compiled from Dart, so it also carries code from the Dart SDK
and Dart packages under BSD-style licenses; the package's `NOTICES` file lists
them.

PDFs written by `fs_write_document` are built with pdfmake
(`src/lib/documents/`), which ships Roboto in its `vfs_fonts.js`. Roboto is
embedded, subset, in each PDF Haruspex writes.

## Bundled conversation voice

Voice conversation speaks with [Pocket TTS](https://github.com/kyutai-labs/pocket-tts)
by [Kyutai](https://kyutai.org/). Haruspex bundles its program unmodified from
the upstream release pinned in `POCKET_TTS_VERSION`. It is under the
[MIT](https://github.com/kyutai-labs/pocket-tts/blob/main/LICENSE) licence.

Haruspex downloads the model and its voices unmodified from
<https://huggingface.co/kyutai/pocket-tts-without-voice-cloning> and doesn't
ship them. The model is by Kyutai, under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Kyutai made the
voices from these recordings, which are in
<https://huggingface.co/kyutai/tts-voices>:

| Voice                          | Recorded by or for                                                               | License                                                       |
| ------------------------------ | -------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| Alba                           | Alba MacKenna                                                                    | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)     |
| Anna, Azelma, Charles, Eponine | The [VCTK corpus](https://datashare.ed.ac.uk/handle/10283/3443), CSTR, Edinburgh | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)     |
| Bill (Boerst), Caro (Davy)     | [LibriVox](https://librivox.org/)                                                | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) |

Copying a saved voice needs another model of Kyutai's, which each user gets
from Kyutai and adds. Haruspex neither ships nor downloads it.

## Speech model for voice input

Voice input is heard by Cohere Transcribe 2.0 Nano, a model by
[Cohere Labs](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano).
Haruspex downloads the GGUF conversion from
<https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF> unmodified and
doesn't ship it. It is under the
[Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0) licence.

## Turn detector

Voice conversation tells a finished sentence from a pause with Smart Turn v3.2,
a model by [pipecat](https://github.com/pipecat-ai/smart-turn). Haruspex
downloads it unmodified from <https://huggingface.co/pipecat-ai/smart-turn-v3>
and doesn't ship it. It is under the
[BSD 2-Clause](https://github.com/pipecat-ai/smart-turn/blob/main/LICENSE)
licence.
