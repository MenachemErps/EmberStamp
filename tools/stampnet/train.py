"""Train the stamp reader and export it for the Rust engine.

    python tools/stampnet/train.py --out crates/ember-core/assets [--steps 6000] [--minutes 80]

Writes (only when the reader reads at least --min-accuracy of the held-out generated stamps; otherwise nothing is
written and the script exits with an error):
  stampnet.bin        the weights (batch-norm folded in), read by `stampnet.rs`
  stampnet_check.bin  one input and the exact output it must give, for the Rust parity test
  stampnet.txt        what it was trained on and how well it reads held-out synthetic stamps

The network is a small CRNN-style reader: five 3x3 conv layers shrink the 32 x 256 crop to a
sequence of 64 columns, two 1-D convolutions give each column some context, and a CTC head says
which character (or nothing) each column shows. Classes: blank, 0-9, apostrophe, space.
"""
import argparse
import os
import random
import struct
import sys
import time

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import synth  # noqa: E402

C = len(synth.ALPHABET) + 1
T = synth.W_IN // 4


class Net(nn.Module):
    CONVS = [(3, 24), (24, 48), (48, 64), (64, 64), (64, 96)]
    POOLS = [(2, 2), (2, 2), None, (2, 1), (2, 1)]

    def __init__(self):
        super().__init__()
        self.convs = nn.ModuleList(nn.Conv2d(i, o, 3, padding=1) for i, o in self.CONVS)
        self.bns = nn.ModuleList(nn.BatchNorm2d(o) for _, o in self.CONVS)
        self.t1 = nn.Conv1d(192, 128, 3, padding=1)
        self.b1 = nn.BatchNorm1d(128)
        self.t2 = nn.Conv1d(128, 128, 3, padding=2, dilation=2)
        self.b2 = nn.BatchNorm1d(128)
        self.fc = nn.Conv1d(128, C, 1)
        self.drop = nn.Dropout(0.1)

    def forward(self, x):  # (N, 3, 32, 256) -> logits (N, C, 64)
        for conv, bn, pool in zip(self.convs, self.bns, self.POOLS):
            x = F.relu(bn(conv(x)))
            if pool:
                x = F.max_pool2d(x, pool)
        n = x.shape[0]
        x = x.reshape(n, 96 * 2, T)
        x = F.relu(self.b1(self.t1(x)))
        x = F.relu(self.b2(self.t2(self.drop(x))))
        return self.fc(self.drop(x))


def fold(conv, bn):
    w = conv.weight.detach().double()
    b = conv.bias.detach().double()
    s = bn.weight.detach().double() / torch.sqrt(bn.running_var.detach().double() + bn.eps)
    shape = [-1] + [1] * (w.dim() - 1)
    return (w * s.reshape(shape)).float(), ((b - bn.running_mean.double()) * s + bn.bias.double()).float()


def export(net, path):
    net.eval()
    tensors = []
    for conv, bn in zip(net.convs, net.bns):
        tensors += list(fold(conv, bn))
    tensors += list(fold(net.t1, net.b1))
    tensors += list(fold(net.t2, net.b2))
    tensors += [net.fc.weight.detach(), net.fc.bias.detach()]
    with open(path, "wb") as f:
        f.write(b"ESN1")
        f.write(struct.pack("<I", len(tensors)))
        for t in tensors:
            a = t.contiguous().numpy().astype("<f4")
            f.write(struct.pack("<I", a.ndim))
            f.write(struct.pack(f"<{a.ndim}I", *a.shape))
            f.write(a.tobytes())


def greedy(logits):  # (C, T) -> text
    best = logits.argmax(0).tolist()
    out, prev = [], 0
    for k in best:
        if k != prev and k != 0:
            out.append(synth.ALPHABET[k - 1])
        prev = k
    return "".join(out).strip()


class Stream(torch.utils.data.IterableDataset):
    def __init__(self, seed):
        self.seed = seed

    def __iter__(self):
        info = torch.utils.data.get_worker_info()
        rng = random.Random(self.seed * 1000 + (info.id if info else 0))
        while True:
            img, text = synth.sample(rng)
            yield torch.from_numpy(synth.prepare(img)), text


def collate(batch):
    xs = torch.stack([b[0] for b in batch])
    texts = [b[1] for b in batch]
    labels = [synth.encode(t) for t in texts]
    flat = torch.tensor([c for l in labels for c in l], dtype=torch.long)
    lens = torch.tensor([len(l) for l in labels], dtype=torch.long)
    return xs, flat, lens, texts


def evaluate(net, val):
    net.eval()
    ok = 0
    with torch.no_grad():
        for i in range(0, len(val), 128):
            xs = torch.stack([torch.from_numpy(v[0]) for v in val[i:i + 128]])
            lg = net(xs)
            for j, v in enumerate(val[i:i + 128]):
                ok += greedy(lg[j]) == v[1].strip()
    net.train()
    return ok / len(val)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--steps", type=int, default=6000)
    ap.add_argument("--batch", type=int, default=64)
    ap.add_argument("--minutes", type=float, default=80)
    ap.add_argument("--workers", type=int, default=3)
    ap.add_argument("--min-accuracy", type=float, default=0.85)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    torch.manual_seed(0)
    t0 = time.time()

    vrng = random.Random(12345)
    val = []
    for _ in range(1500):
        img, text = synth.sample(vrng)
        val.append((synth.prepare(img), text))

    net = Net()
    opt = torch.optim.AdamW(net.parameters(), lr=2e-3, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=3e-3, total_steps=args.steps, pct_start=0.15)
    ctc = nn.CTCLoss(blank=0, zero_infinity=True)
    dl = torch.utils.data.DataLoader(Stream(1), batch_size=args.batch, num_workers=args.workers,
                                     collate_fn=collate, persistent_workers=args.workers > 0)
    best = (-1.0, None)
    step = 0
    log = []
    for xs, flat, lens, _ in dl:
        logits = net(xs)  # N, C, T
        lp = F.log_softmax(logits, 1).permute(2, 0, 1)  # T, N, C
        loss = ctc(lp, flat, torch.full((xs.shape[0],), T, dtype=torch.long), lens)
        opt.zero_grad()
        loss.backward()
        nn.utils.clip_grad_norm_(net.parameters(), 5.0)
        opt.step()
        sched.step()
        step += 1
        out_of_time = (time.time() - t0) / 60 > args.minutes
        if step % 250 == 0 or step == args.steps or out_of_time:
            acc = evaluate(net, val)
            line = f"step {step} loss {loss.item():.3f} val {acc:.3f} ({(time.time() - t0) / 60:.1f} min)"
            print(line, flush=True)
            log.append(line)
            if acc > best[0]:
                best = (acc, {k: v.clone() for k, v in net.state_dict().items()})
        if step >= args.steps or out_of_time:
            break

    net.load_state_dict(best[1])
    net.eval()
    acc = evaluate(net, val)
    # Decide BEFORE writing anything: a reader that is not good enough must leave no files behind (the build bundles whatever
    # is in the output folder, so a half-good reader written first and rejected afterwards would still be picked up).
    if acc < args.min_accuracy:
        print(f"held-out synthetic accuracy {acc:.3f} is below {args.min_accuracy}: not good enough to ship, nothing was written", file=sys.stderr)
        sys.exit(1)
    export(net, os.path.join(args.out, "stampnet.bin"))

    # Parity sample for the Rust test: a clear stamp, its input and the logits it must give.
    crng = random.Random(7)
    img, text = synth.sample(crng)
    while not text:
        img, text = synth.sample(crng)
    x = synth.prepare(img)
    with torch.no_grad():
        lg = net(torch.from_numpy(x)[None])[0]  # C, T
    with open(os.path.join(args.out, "stampnet_check.bin"), "wb") as f:
        f.write(b"ESC1")
        f.write(struct.pack("<I", x.size))
        f.write(x.astype("<f4").tobytes())
        lt = lg.numpy().T.astype("<f4")  # T, C
        f.write(struct.pack("<I", lt.size))
        f.write(lt.tobytes())

    params = sum(p.numel() for p in net.parameters())
    with open(os.path.join(args.out, "stampnet.txt"), "w") as f:
        f.write("Emberstamp stamp reader (tools/stampnet/train.py)\n")
        f.write(f"parameters: {params}\nsteps: {step}  batch: {args.batch}\n")
        f.write(f"held-out synthetic stamps read exactly: {acc:.3f} of {len(val)}\n")
        f.write("This is accuracy on generated stamps, not on real scans.\n\n")
        f.write("\n".join(log) + "\n")
    print(f"exported; held-out synthetic accuracy {acc:.3f}")


if __name__ == "__main__":
    main()
