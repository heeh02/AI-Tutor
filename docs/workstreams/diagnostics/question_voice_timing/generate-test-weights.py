"""Create deliberately constant-output valid test weights for the native Whisper adapter.
This model ignores its input. It has no speech recognition or quality evidence.
"""
from pathlib import Path
import re, struct, numpy as np
import argparse
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--whisper-src",required=True,type=Path,help="whisper.cpp/src directory from whisper-rs-sys 0.15.0")
parser.add_argument("--output",required=True,type=Path)
options=parser.parse_args()
source=options.whisper_src
target=options.output
vocab=51864
audio_ctx=128
state=64
text_ctx=64
n_mels=80
n_audio_layer=4
n_text_layer=1
numbers={'n_vocab':vocab,'n_audio_ctx':audio_ctx,'n_text_ctx':text_ctx,'n_mels':n_mels,
         'n_audio_state':state,'n_text_state':state,'1':1,'3':3,'4*n_audio_state':4*state,'4*n_text_state':4*state}
ids={}
for line in (source/'whisper-arch.h').read_text().splitlines():
    s=re.fullmatch(r'\s*(ASR_SYSTEM_\w+),',line)
    if s: section=s.group(1)
    s=re.search(r'\{(ASR_TENSOR_\w+),\s+"([^"]+)"\}',line)
    if s:ids[section,s.group(1)]=s.group(2)
def ints(f,*args):f.write(struct.pack('<'+'i'*len(args),*args))
with target.open('wb') as f:
    ints(f,0x67676D6C,vocab,audio_ctx,state,1,n_audio_layer,text_ctx,state,1,n_text_layer,n_mels,1,n_mels,201)
    f.write(np.full([n_mels,201],.01,dtype='<f4').tobytes())
    tokens=[chr(i).encode() for i in range(32,127)]
    transcript_token=len(tokens); tokens.append('最终 editable text'.encode())
    ints(f,len(tokens))
    for token in tokens:ints(f,len(token));f.write(token)
    count=0
    for line in (source/'whisper.cpp').read_text().splitlines():
        m=re.search(r'= create_tensor\((ASR_TENSOR_\w+), (ASR_SYSTEM_\w+), ggml_new_tensor_[123]d\(ctx, (GGML_TYPE_F32|wtype|vtype),\s*([^)]*)\)(, i)?\);',line)
        if not m: continue
        key,section,gt,shape,layered=m.groups()
        name=ids[section,key]
        dims=tuple(numbers[s.strip()] for s in shape.split(','))
        loops=(n_audio_layer if section=='ASR_SYSTEM_ENCODER' else n_text_layer) if layered else 1
        for i in range(loops):
            n=(name%i if layered else name).encode()
            gg=0 if gt=='GGML_TYPE_F32' else 1
            t=np.zeros(tuple(reversed(dims)),dtype='<f4' if gg==0 else '<f2')
            if n==b'decoder.ln.bias': t[0]=1
            if n==b'decoder.token_embedding.weight':
                t[50363,0]=70; t[transcript_token,0]=60; t[51863,0]=80
            ints(f,len(dims),len(n),gg,*dims); f.write(n); f.write(t.tobytes());count+=1
print(count,'tensors;',target.stat().st_size,'bytes')
