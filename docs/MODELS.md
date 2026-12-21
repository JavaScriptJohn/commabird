# Model downloads

No models, inference executables or audio recordings ship in this source folder. The native app resolves the following eight files at fixed revisions in [local.rs](../apps/desktop/src-tauri/src/local.rs). The download links go to the file pages on Hugging Face. The app fetches the corresponding file from that same revision.

| File at the selected revision | Bytes | SHA-256 |
| --- | ---: | --- |
| [parakeet-unified-en-0.6b-Q8_0.gguf](https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/blob/7e948f21b7bdbac698d3318db9d350f1096f3b6c/parakeet-unified-en-0.6b-Q8_0.gguf) | 731,357,568 | `4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795` |
| [parakeet-tdt-0.6b-v3-Q8_0.gguf](https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf/blob/85ac09ea12fc4b1112fa76810059364bc6adc9de/parakeet-tdt-0.6b-v3-Q8_0.gguf) | 739,508,576 | `5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7` |
| [ggml-base.en.bin](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin) | 147,964,211 | `a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002` |
| [ggml-small.en-q5_1.bin](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.en-q5_1.bin) | 190,098,681 | `bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30` |
| [ggml-large-v3-turbo-q5_0.bin](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin) | 574,041,195 | `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` |
| [Qwen3.5-2B-Q4_K_M.gguf](https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/blob/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf) | 1,280,835,840 | `aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223` |
| [gemma-4-E4B-it-Q4_0.gguf](https://huggingface.co/ggml-org/gemma-4-E4B-it-GGUF/blob/8903cb408c7df39cde2ed15fac397e6d7be92951/gemma-4-E4B-it-Q4_0.gguf) | 4,590,807,392 | `a555b900214b477d8880e7832e0b8925e139b0159640036b09fe472b6f2097f2` |
| [silero-vad-v6.2-F32.gguf](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/blob/97bbd75179f535e4708bccdf61e9278b8b60dfc7/silero-vad-v6.2-F32.gguf) | 1,241,056 | `0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6` |

## How verification works

The app writes a partial download, bounds the number of bytes, verifies the length and SHA-256, then moves it into place. A failed check leaves the existing model alone. Existing files in the app profile are trusted on reuse. If a model is corrupted on disk, remove it in Voice & AI and download it again. Only use a model folder controlled by your user account.

The published hashes can be compared with the selected repositories’ Git LFS object pointers. The speech replay checks Whisper base.en and Silero from the full downloads. Hashes identify files. Check redistribution rights separately.

Windows and Linux can also install a pinned [llama.cpp runtime](https://github.com/ggml-org/llama.cpp/releases/tag/b13105) for local text cleanup. Its platform archive sizes and hashes are in [llm.rs](../apps/desktop/src-tauri/src/llm.rs). The optional runtime is separate from the eight model files.

## Before distribution

Check terms for each upstream model, conversion and runtime separately. In particular the [pinned English Parakeet conversion](https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/blob/7e948f21b7bdbac698d3318db9d350f1096f3b6c/README.md) and the [original NVIDIA model](https://huggingface.co/nvidia/parakeet-unified-en-0.6b) have differing license metadata. Resolve this before including weights or advertising redistribution rights. This inventory identifies downloads requested by the desktop app.
