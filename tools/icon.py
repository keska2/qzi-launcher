"""Draws the QZI Launcher icon and writes the Windows resources (icon, version, manifest). Needs only Python.
Run it again after changing the version in Cargo.toml."""
import struct, zlib, math
def render(n, ss=3):
    N=n*ss; px=[]
    def inside(x,y,poly):
        r=False; j=len(poly)-1
        for i in range(len(poly)):
            (a,b),(c,d)=poly[i],poly[j]
            if (b>y)!=(d>y) and x<(c-a)*(y-b)/(d-b)+a: r=not r
            j=i
        return r
    top=[(.5,.17),(.80,.335),(.5,.50),(.20,.335)]; left=[(.20,.335),(.5,.50),(.5,.84),(.20,.675)]; right=[(.80,.335),(.5,.50),(.5,.84),(.80,.675)]
    def col(x,y):
        r=.23; dx=max(abs(x-.5)-(.5-r),0); dy=max(abs(y-.5)-(.5-r),0)
        if math.hypot(dx,dy)>r: return (0,0,0,0)
        t=(x+y)/2; c=(int(44-30*t),)*3
        g=max(0,1-math.hypot(x-.25,y-.1)/.7); c=tuple(min(255,int(v+38*g*g)) for v in c)
        for poly,cc in ((top,(245,245,245)),(left,(150,150,150)),(right,(82,82,82))):
            if inside(x,y,poly):
                c=cc
                if poly is top:
                    u=((x-.5)/.30+(y-.335)/.165)/2; v=((y-.335)/.165-(x-.5)/.30)/2; d=max(abs(u),abs(v))
                    if .17<d<.33 or (u>.1 and abs(v)<.09 and u<.45): c=(48,48,48)
        return (*c,255)
    buf=[[col((i+.5)/N,(j+.5)/N) for i in range(N)] for j in range(N)]
    out=bytearray()
    for j in range(n):
        for i in range(n):
            s=[buf[j*ss+b][i*ss+a] for a in range(ss) for b in range(ss)]; A=sum(p[3] for p in s)
            out+=bytes([*(int(sum(p[k]*p[3] for p in s)/A) if A else 0 for k in range(3)), A//len(s)])
    return bytes(out)
def png(rgba,n):
    ch=lambda t,d: struct.pack('>I',len(d))+t+d+struct.pack('>I',zlib.crc32(t+d))
    raw=b''.join(b'\0'+rgba[i*n*4:(i+1)*n*4] for i in range(n))
    return b'\x89PNG\r\n\x1a\n'+ch(b'IHDR',struct.pack('>IIBBBBB',n,n,8,6,0,0,0))+ch(b'IDAT',zlib.compress(raw,9))+ch(b'IEND',b'')
sizes=[16,24,32,48,64,128,256]; im={n:render(n) for n in sizes}; ps=[png(im[n],n) for n in sizes]
open('assets/icon-64.rgba','wb').write(im[64]); open('assets/icon-256.png','wb').write(ps[-1])
off=6+16*len(sizes); ico=struct.pack('<HHH',0,1,len(sizes))
for n,p in zip(sizes,ps): ico+=struct.pack('<BBBBHHII',n%256,n%256,0,0,1,32,len(p),off); off+=len(p)
open('assets/icon.ico','wb').write(ico+b''.join(ps))

# Windows resource file, linked into the launcher by build.rs
import re
version=re.search(r'^version = "(.+?)"',open('Cargo.toml').read(),re.M).group(1); nums=[*map(int,version.split('.')),0]
pad=lambda b: b+b'\0'*(-len(b)%4)
def res(kind,name,data,lang=1033):
    head=struct.pack('<HHHHIHHII',0xffff,kind,0xffff,name,0,0x1030,lang,0,0); return pad(struct.pack('<II',len(data),len(head)+8)+head+data)
def node(key,value=b'',kids=b'',text=0,count=None):
    body=pad(struct.pack('<HHH',0,count if count is not None else len(value),text)+(key+'\0').encode('utf-16le'))+pad(value)+kids; return pad(struct.pack('<H',len(body))+body[2:])
def string(k,v): d=(v+'\0').encode('utf-16le'); return node(k,d,text=1,count=len(d)//2)
ms,ls=nums[0]<<16|nums[1],nums[2]<<16|nums[3]
fixed=struct.pack('<13I',0xfeef04bd,0x10000,ms,ls,ms,ls,0x3f,0,0x40004,1,0,0,0)
info={'CompanyName':'QZI','FileDescription':'QZI Launcher','FileVersion':version,'InternalName':'qzi-minecraft','OriginalFilename':'QZI Launcher.exe','ProductName':'QZI Launcher','ProductVersion':version,'LegalCopyright':'Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.'}
ver=node('VS_VERSION_INFO',fixed,node('StringFileInfo',b'',node('040904b0',b'',b''.join(string(k,v) for k,v in info.items()),1),1)+node('VarFileInfo',b'',node('Translation',struct.pack('<HH',1033,1200)),1))
manifest=b'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness><longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware></windowsSettings></application>
</assembly>'''
open('assets/app.manifest','wb').write(manifest)
group=struct.pack('<HHH',0,1,len(sizes))+b''.join(struct.pack('<BBBBHHIH',n%256,n%256,0,0,1,32,len(p),i+1) for i,(n,p) in enumerate(zip(sizes,ps)))
open('assets/app.res','wb').write(struct.pack('<IIHHHHIHHII',0,32,0xffff,0,0xffff,0,0,0,0,0,0)+b''.join(res(3,i+1,p) for i,p in enumerate(ps))+res(14,1,group)+res(16,1,ver)+res(24,1,manifest))
