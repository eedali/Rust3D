# DNA of a .blend: dna.py file Struct...  prints the fields of the structs, read from the file itself
import sys,struct,re
def load(f):
    b=open(f,'rb').read()
    if b[:4]==b'\x28\xb5\x2f\xfd':
        import zstandard; b=zstandard.ZstdDecompressor().stream_reader(b, read_across_frames=True).read()
    elif b[:2]==b'\x1f\x8b':
        import gzip; b=gzip.decompress(b)
    return b
def blocks(b):
    if b[7:9].isdigit(): p=int(b[7:9]); big=True; ps=8
    else: p=12; big=False; ps=8 if b[7:8]==b'-' else 4
    while p<len(b):
        c=b[p:p+4]
        if big: nr,old,ln,n=struct.unpack_from('<iQqq',b,p+4); h=32
        elif ps==8: ln,old,nr,n=struct.unpack_from('<iQii',b,p+4); h=24
        else: ln,old,nr,n=struct.unpack_from('<iIii',b,p+4); h=20
        yield c.rstrip(b'\0').decode(),old,nr,n,p+h,ln
        if c==b'ENDB': return
        p+=h+ln
def dna(b,o,ln):
    p=o+4; 
    def names(p):
        n=struct.unpack_from('<i',b,p+4)[0]; p+=8; l=[]
        for _ in range(n): e=b.index(0,p); l.append(b[p:e].decode()); p=e+1
        return l,o+((p-o+3)&~3)
    N,p=names(p); T,p=names(p)
    p+=4; L=struct.unpack_from('<%dH'%len(T),b,p); p+=2*len(T); p=o+((p-o+3)&~3)
    n=struct.unpack_from('<i',b,p+4)[0]; p+=8; S=[]
    for _ in range(n):
        t,k=struct.unpack_from('<HH',b,p); p+=4; F=[]
        for _ in range(k): a,c=struct.unpack_from('<HH',b,p); p+=4; F.append((T[a],N[c]))
        S.append((T[t],L[t],F))
    return S
if __name__=='__main__':
    b=load(sys.argv[1]); print(b[:17]); B=list(blocks(b)); d=[x for x in B if x[0]=='DNA1'][0]; S=dna(b,d[4],d[5])
    if len(sys.argv)==2:
        from collections import Counter
        print(Counter((x[0],S[x[2]][0]) for x in B)); print(len(S))
    for w in sys.argv[2:]:
        for n,sz,F in S:
            if n==w: print(n,sz,'{',', '.join(t+' '+f for t,f in F),'}')
