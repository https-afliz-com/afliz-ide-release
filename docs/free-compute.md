# Free GPU notebooks for bigger models (Kaggle, Google Colab)

KOY IDE 2 runs small local models on your own computer (Settings → This computer recommends a size, from
Qwen2.5-Coder 1.5B up to 32B). When your computer is too small for the model you want, a free notebook service can
lend you a GPU for a while: you start a model server in the notebook and add it to KOY as a
**Custom OpenAI-compatible** provider.

Read this first:

- **It is not local.** Your prompts and the code you send leave your computer and go to the notebook service. KOY
  treats such a server as a cloud provider: you must allow workspace data for it, and **Privacy mode blocks it**.
  Don't use it for code you may not share.
- **Free quotas change.** Kaggle and Colab decide how much free GPU or TPU time you get, which accelerators they
  offer and how long a session may run, and they change this without notice. This guide names the kinds of limits,
  not numbers: check the services' own pages below for today's rules.
- **Read the terms.** Each service has rules for what free notebooks may be used for. Colab's FAQ lists uses that
  aren't allowed on its free tier, and some of them concern remote access and tunnels — read it before you expose a
  server from a notebook.

## The limits you will meet

- **Weekly or rolling quota** of accelerator time (GPU and TPU hours). Kaggle shows yours in the notebook editor;
  Colab doesn't publish a fixed number and gives less when demand is high.
- **Session length:** a notebook stops after a maximum runtime, and earlier when it is idle. Your server stops with it,
  and so does the model in memory — the next session downloads it again.
- **Which accelerator:** you pick from what the service offers today (see `nvidia-smi` in the notebook for the GPU you
  got and its memory). A free GPU isn't guaranteed.
- **Internet access:** a notebook may need it switched on (Kaggle asks you to verify a phone number first) to download
  models and to reach a tunnel.

Official pages:

- Kaggle Notebooks: [kaggle.com/docs/notebooks](https://www.kaggle.com/docs/notebooks)
- Google Colab FAQ (usage limits, what the free tier allows): [research.google.com/colaboratory/faq.html](https://research.google.com/colaboratory/faq.html)

## Which model sizes fit

What decides it is the GPU's memory. A model's weights need roughly:

- **4-bit** (Q4 GGUF, AWQ, GPTQ): about 0.6 GB per billion parameters
- **8-bit** (Q8): about 1.1 GB per billion parameters
- **16-bit** (FP16, BF16): about 2 GB per billion parameters

Add 1–3 GB for the context (the KV cache grows with the context length) and the runtime. So, for one GPU:

- **Up to 8 GB:** Qwen2.5-Coder 7B in 4-bit
- **12–16 GB:** Qwen2.5-Coder 7B in 8-bit, or 14B in 4-bit
- **24 GB:** Qwen2.5-Coder 32B in 4-bit, with a short context
- **Two GPUs:** llama.cpp and vLLM can split one model across both, so their memory adds up (minus some overhead)

If a size doesn't fit, take the next smaller one or a stronger quantization; a 7B coder model in 4-bit fits on most
GPUs these services have offered. **TPUs** don't run llama.cpp or Ollama: they need a JAX or PyTorch/XLA serving
stack. For KOY, a GPU notebook is the simple path.

## Run a server in the notebook

llama.cpp's `llama-server` speaks the OpenAI API, so KOY talks to it like to any OpenAI-compatible server. In a GPU
notebook (build llama.cpp with CUDA, or install a CUDA build), start it with a key of your own, because a tunnel makes
the server reachable from the internet:

```
llama-server -hf Qwen/Qwen2.5-Coder-7B-Instruct-GGUF:Q4_K_M --host 127.0.0.1 --port 8080 --api-key <a long random key> -c 16384 -ngl 999
```

vLLM (`vllm serve <model> --api-key <key>`) and Ollama (its OpenAI-compatible API is under `/v1`) work the same way.

Then make the port reachable from your computer with a tunnel (for example `cloudflared tunnel --url
http://127.0.0.1:8080`, which prints an `https://….trycloudflare.com` address), if the service's terms allow it.

## Add it to KOY

1. Connections → Model keys → **Add provider** → **Custom OpenAI-compatible**.
2. Endpoint: the tunnel's address followed by `/v1` (`https://….trycloudflare.com/v1`).
3. Allow workspace data (it is a cloud provider for KOY), then paste the key you gave `--api-key` in the terminal KOY
   opens.
4. **Test & refresh models**, then switch the model on.

The address changes every time the notebook restarts: edit the provider's endpoint (Connections → the provider →
credentials) and test again. When the notebook stops, KOY AI Router moves on to your other models.

## On your own computer instead

The same `llama-server` command without the tunnel, on your own computer, is a **local** server: add it as a Custom
OpenAI-compatible provider with the endpoint `http://127.0.0.1:8080/v1`, allow workspace data (it stays on this
computer) and give any key (or the one you passed to `--api-key`). KOY treats a custom provider on this computer's
loopback address as local, so it keeps working in Privacy mode — KOY can't see whether such a server forwards your
prompts elsewhere (a proxy to a cloud API, say), so only add servers that run the model themselves. On a Mac with Apple silicon, the **MLX** provider runs models with Apple's `mlx-lm` the same way
(README → Agent runner and local models).
