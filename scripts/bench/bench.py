"""SnipClip benchmark driver. Runs a build made with the identifier com.ander507.snipclip.bench,
so it never opens the real vault. Usage: bench.py EXE {startup|idle|search|palette|replay} [args]"""
import sys,os,time,json,subprocess,ctypes,shutil,statistics as st,sqlite3,urllib.request,random,threading
import psutil,atexit
from ctypes import wintypes as w
EXE=sys.argv[1]; MODE=sys.argv[2]
ID="com.ander507.snipclip.bench"
DATA=os.path.join(os.path.dirname(os.path.abspath(__file__)),"box","home","AppData","Roaming",ID)
PORT=9377
u=ctypes.windll.user32
def pct(a,p):
    a=sorted(a); k=(len(a)-1)*p/100; f=int(k); c=min(f+1,len(a)-1); return a[f]+(a[c]-a[f])*(k-f)
def summ(a): return dict(n=len(a),median=round(st.median(a),2),p95=round(pct(a,95),2),p99=round(pct(a,99),2),min=round(min(a),2),max=round(max(a),2))
def windows(pid):
    out=[]
    @ctypes.WINFUNCTYPE(ctypes.c_bool,w.HWND,w.LPARAM)
    def cb(h,_):
        p=w.DWORD(); u.GetWindowThreadProcessId(h,ctypes.byref(p))
        if p.value==pid:
            b=ctypes.create_unicode_buffer(200); u.GetWindowTextW(h,b,200); out.append((h,b.value,bool(u.IsWindowVisible(h))))
        return True
    u.EnumWindows(cb,0); return out
def launch(cdp=False,args=()):
    env=dict(os.environ); box=os.path.join(os.path.dirname(os.path.abspath(__file__)),"box")
    for d in("tmp","home/Videos","home/Pictures","home/AppData/Roaming","home/AppData/Local"): os.makedirs(os.path.join(box,d),exist_ok=True)
    env.update(TEMP=os.path.join(box,"tmp"),TMP=os.path.join(box,"tmp"),USERPROFILE=os.path.join(box,"home"))
    if cdp: env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"]=f"--remote-debugging-port={PORT} --remote-allow-origins=*"
    t=time.perf_counter(); p=subprocess.Popen([EXE,*args],env=env,stdout=subprocess.DEVNULL,stderr=open(os.path.join(os.path.dirname(__file__),"app.err"),"ab")); atexit.register(kill,p); return p,t
def tree(pid):
    try: r=psutil.Process(pid); return [r]+r.children(recursive=True)
    except psutil.Error: return []
def kill(p):
    for x in reversed(tree(p.pid)):
        try: x.kill()
        except psutil.Error: pass
    time.sleep(1.0)
def mem(pid):
    r={}
    for x in tree(pid):
        try:
            m=x.memory_full_info(); n=x.name().lower(); e=r.setdefault(n,[0,0,0,0]); e[0]+=1; e[1]+=m.wset; e[2]+=m.uss; e[3]+=m.private
        except psutil.Error: pass
    r["TOTAL"]=[sum(v[i] for v in r.values()) for i in range(4)]
    return {k:dict(procs=v[0],ws_mb=round(v[1]/2**20,1),private_ws_mb=round(v[2]/2**20,1),commit_mb=round(v[3]/2**20,1)) for k,v in r.items()}
def cpu(pid):
    r={}
    for x in tree(pid):
        try: c=x.cpu_times(); r[x.pid]=(x.name().lower(),c.user+c.system)
        except psutil.Error: pass
    return r
def cpu_pct(pid,secs):
    a=cpu(pid); t=time.perf_counter(); time.sleep(secs); b=cpu(pid); dt=time.perf_counter()-t; d={}
    for k,(n,v) in b.items():
        if k in a: d[n]=d.get(n,0)+v-a[k][1]
    N=psutil.cpu_count(); r={n:round(100*v/dt/N,3) for n,v in d.items()}; r["TOTAL_pct_of_machine"]=round(100*sum(d.values())/dt/N,3); r["TOTAL_pct_of_core"]=round(100*sum(d.values())/dt,2); return r
class Page:
    def __init__(s,match):
        import websocket
        for _ in range(100):
            try:
                l=json.load(urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json",timeout=2)); c=[x for x in l if match(x["url"])]
                if c: break
            except Exception: pass
            time.sleep(.1)
        else: raise SystemExit("no CDP page")
        s.ws=websocket.create_connection(c[0]["webSocketDebuggerUrl"],timeout=120); s.i=0
    def ev(s,js):
        s.i+=1; s.ws.send(json.dumps(dict(id=s.i,method="Runtime.evaluate",params=dict(expression=js,awaitPromise=True,returnByValue=True))))
        while True:
            m=json.loads(s.ws.recv())
            if m.get("id")==s.i:
                r=m["result"]
                if "exceptionDetails" in r: raise RuntimeError(json.dumps(r["exceptionDetails"])[:600])
                return r["result"].get("value")
main_page=lambda url:"mode=" not in url and "view=" not in url
def wait_visible(p,t,title="SnipClip",to=20):
    while time.perf_counter()-t<to:
        if any(v and n==title for _,n,v in windows(p.pid)): return (time.perf_counter()-t)*1000
        time.sleep(.002)
def seed(n,pinned_all=True,chars=220):
    db=os.path.join(DATA,"snipclip.db"); c=sqlite3.connect(db); random.seed(7)
    words=[f"w{random.randrange(10**6):06d}" for _ in range(20000)]+"error invoice server password meeting deploy docker select banana kernel".split()*40
    have=c.execute("select count(*) from items").fetchone()[0]; rows=[]
    base=time.time()
    for i in range(have,n):
        s=" ".join(random.choice(words) for _ in range(chars//8)); ts=time.strftime("%Y-%m-%dT%H:%M:%S+00:00",time.gmtime(base-(n-i)*30)); rows.append(("text",s,s[:200],1 if pinned_all else 0,ts))
    c.executemany("insert into items(content_type,content,preview,is_pinned,created_at) values(?,?,?,?,?)",rows)
    c.execute("insert into items_fts(rowid,body,content_type) select id,content,content_type from items where id not in (select rowid from items_fts)")
    c.commit(); print("rows",c.execute("select count(*) from items").fetchone()[0],"db MB",round(os.path.getsize(db)/2**20,1)); c.close()
if MODE=="startup":
    n=int(sys.argv[3]); vis=[];fcp=[];ready=[]
    for i in range(n+1):
        p,t=launch(); v=wait_visible(p,t); time.sleep(3); kill(p)
        if i: vis.append(v)
    print("window_visible_ms",summ(vis))
    for i in range(n+1):
        t0=time.time()*1000; p,t=launch(cdp=True); time.sleep(5); pg=Page(main_page)
        r=pg.ev("({o:performance.timeOrigin,f:(performance.getEntriesByName('first-contentful-paint')[0]||{}).startTime})")
        if i and r["f"]: fcp.append(r["o"]+r["f"]-t0)
        kill(p)
    print("first_contentful_paint_ms",summ(fcp))
elif MODE=="idle":
    settle=int(sys.argv[3]); secs=int(sys.argv[4]); p,t=launch(args=sys.argv[5:]); time.sleep(settle)
    io0=sum(x.io_counters().write_bytes for x in tree(p.pid)); print("mem",json.dumps(mem(p.pid),indent=1)); print("cpu",cpu_pct(p.pid,secs)); io1=sum(x.io_counters().write_bytes for x in tree(p.pid))
    print("write_KB",(io1-io0)//1024,"handles",sum(x.num_handles() for x in tree(p.pid)),"threads",psutil.Process(p.pid).num_threads()); kill(p)
elif MODE=="search":
    n=int(sys.argv[3]); seed(n); p,t=launch(cdp=True); print("visible_ms",wait_visible(p,t)); time.sleep(4); pg=Page(main_page)
    def run(cmd,args,reps=60):
        return pg.ev("(async()=>{const o=[];const A=%s;for(let i=0;i<%d;i++){const a=A[i%%A.length];const t=performance.now();const r=await window.__TAURI_INTERNALS__.invoke('%s',a);o.push(performance.now()-t);window.__n=r.length}return o})()"%(json.dumps(args),reps,cmd))
    for lab,cmd,args in [("fts common word","search_clipboard",[{"query":q,"limit":50} for q in("error","docker","invoice","banana")]),("fts prefix 1 char","search_clipboard",[{"query":q,"limit":50} for q in("w","e","d")]),("no hit -> LIKE scan","search_clipboard",[{"query":q,"limit":50} for q in("zzqqxx","nothinghere")]),("vault search box","list_items",[{"category":None,"query":q,"limit":200} for q in("error","docker","zzqqxx")]),("list 200","list_items",[{"category":None,"query":None,"limit":200}]),("category_counts","category_counts",[{}])]:
        a=run(cmd,args); print(f"{lab:22}",summ(a),"rows",pg.ev("window.__n"))
    print("mem",mem(p.pid)["TOTAL"]); kill(p)
elif MODE=="palette":
    p,t=launch(cdp=True); time.sleep(6); m=Page(main_page); pal=Page(lambda x:"view=palette" in x); hs=[h for h,n,_ in windows(p.pid) if n=="SnipClip Palette"]; vis=[];paint=[];cal=[]
    for _ in range(50):
        a=time.perf_counter(); d=pal.ev('performance.timeOrigin+performance.now()'); b=time.perf_counter(); cal.append((b-a,d-(a+b)/2*1000))
    rtt,off=min(cal); print('clock calibration error <= ms',round(rtt*500,2))
    for i in range(int(sys.argv[3])+1):
        pal.ev("window.__p=new Promise(r=>{const f=()=>document.visibilityState==='visible'&&requestAnimationFrame(()=>requestAnimationFrame(()=>r(performance.timeOrigin+performance.now())));document.addEventListener('visibilitychange',f,{once:true});window.addEventListener('focus',()=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(performance.timeOrigin+performance.now()))),{once:true})});1")
        res=[]
        def poll():
            while time.perf_counter()-T<3:
                if u.IsWindowVisible(hs[0]): res.append((time.perf_counter()-T)*1000); return
                time.sleep(0)
        T=time.perf_counter(); th=threading.Thread(target=poll); th.start(); m.ev("window.__TAURI_INTERNALS__.invoke('show_command_palette').then(()=>1)"); th.join()
        d=pal.ev("Promise.race([window.__p,new Promise(r=>setTimeout(()=>r(0),1500))])")
        if i and res: vis.append(res[0])
        if i and d: paint.append(d-off-T*1000)
        time.sleep(.3); m.ev("window.__TAURI_INTERNALS__.invoke('hide_command_palette').then(()=>1)"); time.sleep(.5)
    print("palette_visible_ms",summ(vis) if vis else None); print("palette_painted_ms",summ(paint) if paint else None); kill(p)
elif MODE=="replay":
    fps,res,secs=int(sys.argv[3]),sys.argv[4],int(sys.argv[5]); p,t=launch(cdp=True); time.sleep(6); m=Page(main_page)
    inv=lambda c,a="{}":m.ev(f"window.__TAURI_INTERNALS__.invoke('{c}',{a})")
    before=mem(p.pid); inv("get_settings"); m.ev(f"(async()=>{{const I=window.__TAURI_INTERNALS__.invoke;const s=await I('get_settings');Object.assign(s,{{replayEnabled:true,replayHotkey:'Control+Alt+F11',replaySeconds:30,replayFps:{fps},replayResolution:'{res}',replayQuality:'medium',replayNotifySound:false,replayNotifyPopup:false}});await I('update_settings',{{settings:s}});return 1}})()")
    time.sleep(25); print("status",inv("replay_status")); print("mem before",before["TOTAL"]); print("mem replay",json.dumps(mem(p.pid)))
    ff=[x for x in tree(p.pid) if "ffmpeg" in x.name().lower()]; print("ffmpeg procs",[(x.pid,x.cmdline()[1:]) for x in ff][:1])
    io0=sum(x.io_counters().write_bytes for x in ff); t0=time.time(); print("cpu",cpu_pct(p.pid,secs)); print("disk MB/s",round((sum(x.io_counters().write_bytes for x in ff)-io0)/2**20/(time.time()-t0),2))
    print("gpu",subprocess.run("nvidia-smi pmon -c 3 -s um",capture_output=True,text=True,shell=True).stdout if ff else "")
    sv=[];paths=[]
    for i in range(6):
        t1=time.perf_counter(); r=inv("save_replay_clip"); sv.append((time.perf_counter()-t1)*1000); paths.append(r); time.sleep(3)
    print("save_ms",[round(x) for x in sv],summ(sv)); json.dump(paths,open(os.path.join(os.path.dirname(__file__),f"clips_{fps}_{res}.json"),"w")); print("clip",{k:v for k,v in paths[-1].items() if k in("content","width","height")}); kill(p)
    print("ffmpeg left after hard kill",[x.pid for x in ff if x.is_running()])

elif MODE=="pixels":
    g=ctypes.windll.gdi32; W=96; u.SetProcessDPIAware()
    for f in(u.GetDC,g.CreateCompatibleDC,g.CreateDIBSection,g.SelectObject): f.restype=ctypes.c_void_p
    p,t=launch(cdp=True); time.sleep(6); m=Page(main_page); h=[h for h,n,_ in windows(p.pid) if n=="SnipClip Palette"][0]
    m.ev("window.__TAURI_INTERNALS__.invoke('show_command_palette').then(()=>1)"); time.sleep(1); rc=w.RECT(); u.GetWindowRect(h,ctypes.byref(rc)); print("rect",rc.left,rc.top,rc.right,rc.bottom)
    dc=ctypes.c_void_p(u.GetDC(None)); md=ctypes.c_void_p(g.CreateCompatibleDC(dc)); hd=(ctypes.c_uint32*10)(40,W,(-W)&0xffffffff,1|32<<16,0,0,0,0,0,0); bits=ctypes.c_void_p(); b=ctypes.c_void_p(g.CreateDIBSection(dc,hd,0,ctypes.byref(bits),None,0)); g.SelectObject(md,b)
    X=rc.left+(rc.right-rc.left)//4; Y=rc.top+(rc.bottom-rc.top)//2
    def grab(): g.BitBlt(md,0,0,W,W,dc,X,Y,0x00CC0020); g.GdiFlush(); return ctypes.string_at(bits,W*W*4)
    def diff(a,b): return sum(1 for i in range(0,len(a),16) if abs(a[i]-b[i])>12)/(len(a)/16)
    m.ev("window.__TAURI_INTERNALS__.invoke('hide_command_palette').then(()=>1)"); time.sleep(.6); out=[];gap=[];bad=0
    for i in range(int(sys.argv[3])):
        base=grab(); m.i+=1; T=time.perf_counter(); m.ws.send(json.dumps(dict(id=m.i,method="Runtime.evaluate",params=dict(expression="window.__TAURI_INTERNALS__.invoke('show_command_palette')")))); f=[]
        while time.perf_counter()-T<.6: x=grab(); f.append(((time.perf_counter()-T)*1000,x))
        ref=f[-1][1]
        if diff(base,ref)<.05: bad+=1
        else:
            k=len(f)-1
            while k>0 and diff(f[k-1][1],ref)<.02: k-=1
            out.append(f[k][0]); gap.append(max(b[0]-a[0] for a,b in zip(f,f[1:])))
        m.ws.recv(); m.ev("window.__TAURI_INTERNALS__.invoke('hide_command_palette').then(()=>1)"); time.sleep(.5)
    print("content_stable_on_screen_ms",summ(out) if out else None,"indistinct",bad,"worst grab gap",round(max(gap),1) if gap else None); kill(p)
