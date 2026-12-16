#!/usr/bin/env bash
set -euo pipefail

# Converts an FP16 ONNX super-resolution model (e.g. 2x_Adore_renarchi_fp16.onnx)
# to FP16-storage NCNN (.ncnn.param + .ncnn.bin) using CPU-only PyTorch + pnnx + ncnnoptimize.

INPUT_ONNX="${1:-${HOME}/Downloads/2x_Adore_renarchi_fp16.onnx}"
OUT_DIR="${2:-${XDG_DATA_HOME:-$HOME/.local/share}/aniwatch/models}"
MODEL_NAME="${3:-2x_adore_renarchi_fp16}"

if [[ ! -f "$INPUT_ONNX" ]]; then
  echo "Input ONNX model not found: $INPUT_ONNX" >&2
  exit 1
fi

if ! command -v uv >/dev/null 2>&1; then
  echo "uv is required (https://docs.astral.sh/uv/)" >&2
  exit 1
fi

if ! command -v ncnnoptimize >/dev/null 2>&1; then
  echo "ncnnoptimize is required (install ncnn)" >&2
  exit 1
fi

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

uv venv --python 3.12 "$WORKDIR/venv"
uv pip install --python "$WORKDIR/venv/bin/python" --torch-backend=cpu pnnx onnx onnxruntime

# Cast FP16 ONNX tensors/casts to FP32 so pnnx folds all constants cleanly.
"$WORKDIR/venv/bin/python" - "$INPUT_ONNX" "$WORKDIR/model_fp32.onnx" << 'PY'
import sys
import numpy as np
import onnx
from onnx import TensorProto, numpy_helper

src, dst = sys.argv[1], sys.argv[2]
model = onnx.load(src)

def convert_tensor(t):
    if t.data_type == TensorProto.FLOAT16:
        arr = numpy_helper.to_array(t).astype(np.float32)
        t.CopyFrom(numpy_helper.from_array(arr, name=t.name))

for init in model.graph.initializer:
    convert_tensor(init)

for vi in list(model.graph.input) + list(model.graph.output) + list(model.graph.value_info):
    if vi.type.tensor_type.elem_type == TensorProto.FLOAT16:
        vi.type.tensor_type.elem_type = TensorProto.FLOAT

for node in model.graph.node:
    for attr in node.attribute:
        if attr.type == onnx.AttributeProto.TENSOR:
            convert_tensor(attr.t)
        elif attr.type == onnx.AttributeProto.TENSORS:
            for t in attr.tensors:
                convert_tensor(t)
    if node.op_type == "Cast":
        for attr in node.attribute:
            if attr.name == "to" and attr.i == TensorProto.FLOAT16:
                attr.i = TensorProto.FLOAT

onnx.save(model, dst)
PY

(cd "$WORKDIR" && "$WORKDIR/venv/bin/pnnx" model_fp32.onnx "inputshape=[1,3,144,144]")

# Lower 6D PixelUnshuffle (Tensor.reshape -> Permute -> Reshape) to native NCNN Reorg.
"$WORKDIR/venv/bin/python" - "$WORKDIR/model_fp32.ncnn.param" "$WORKDIR/model_fixed.ncnn.param" << 'PY'
import sys

src, dst = sys.argv[1], sys.argv[2]
with open(src) as f:
    text = f.read()

old_hdr = "70 79"
new_hdr = "68 77"
old_block = """Tensor.reshape           Tensor.reshape_6         1 1 6 7
Permute                  permute_67               1 1 7 8 0=0
Reshape                  reshape_68               1 1 8 9 0=110 1=110 2=12"""
new_block = """Reorg                    pixelunshuffle_0         1 1 6 9 0=2 1=0"""

if old_block in text and old_hdr in text:
    text = text.replace(old_hdr, new_hdr, 1).replace(old_block, new_block, 1)

with open(dst, "w") as f:
    f.write(text)
PY

mkdir -p "$OUT_DIR"
ncnnoptimize \
  "$WORKDIR/model_fixed.ncnn.param" \
  "$WORKDIR/model_fp32.ncnn.bin" \
  "$OUT_DIR/${MODEL_NAME}.ncnn.param" \
  "$OUT_DIR/${MODEL_NAME}.ncnn.bin" \
  65536

echo "Installed NCNN FP16 model to $OUT_DIR/${MODEL_NAME}.ncnn.{param,bin}"
