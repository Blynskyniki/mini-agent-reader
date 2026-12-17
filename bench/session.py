"""Loopback-only integration and latency checks for MAR."""
import argparse
import json
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

class Site(BaseHTTPRequestHandler):
    def log_message(self,*args):
        pass

    def do_GET(self):
        if self.path=='/stall':
            time.sleep(6)
            return
        self.send_response(200)
        self.send_header('Content-Type', 'text/javascript' if self.path.endswith('.js') else 'text/css' if self.path.endswith('.css') else 'text/html; charset=utf-8')
        self.end_headers()
        if self.path=='/style.css':
            self.wfile.write(b'.row {display:flex;gap:12px} .item {width:80px;height:40px} .grid{display:grid;grid-template-columns: 90px 1fr;}')
        elif self.path=='/geometry':
            self.wfile.write(b"""<link rel="stylesheet" href="/style.css"><body>
              <div class=row><button class=item>L</button><button class=item>R</button></div>
              <div class=grid><button>A</button><button>B</button></div>
              <h2 id=test>Wait</h2><script>
                const item=document.querySelector('.item'), output=document.querySelector('h2');
                const count=Number(sessionStorage.getItem('counter')||0)+1;
                sessionStorage.setItem('counter',String(count));
                let resized=false, visible=false;
                function update(){ output.textContent=[count,resized,visible].join('/'); }
                new ResizeObserver(([e])=>{resized=e.contentRect.width===80;update()}).observe(item);
                new IntersectionObserver(([e])=>{visible=e.isIntersecting;update()}).observe(item);
              </script></body>""")
        elif self.path == '/slow':
            self.wfile.write(b'<body><main><h1>EARLY</h1><p>First paragraph of the article. More facts and details for the reader.</p><script src="/a.js"></script><script defer src="/d.js"></script>')
            self.wfile.flush()
            time.sleep(.65)
            self.wfile.write(b'<p id="tail">Final paragraph.</p></main></body>')
        elif self.path=='/a.js':
            self.server.script_time=time.monotonic()
            self.wfile.write(b'document.querySelector("h1").textContent=document.getElementById("tail")?"WRONG":"BLOCKING"')
        elif self.path=='/d.js':
            self.wfile.write(b'document.getElementById("tail").textContent="DEFERRED"')
        else:
            self.wfile.write(b"""<title>Shop</title><body><main><h1>Stationery</h1>
              <input placeholder="Search"><input type=password value="private-value">
              <button onclick="setTimeout(()=>this.textContent='Saved',50)">Save</button>
              <select><option value="A">Alpha</option><option value="B">Beta</option></select>
              <a href="/next">Next</a><p>Details</p></main></body>""")

def check_stream(binary,url,site):
    start=time.monotonic()
    with subprocess.Popen([binary,'--allow-private','stream',url+'slow'],stdout=subprocess.PIPE,text=True) as proc:
        events=[(json.loads(line),time.monotonic()-start) for line in proc.stdout]
        assert proc.wait()==0
    print(events,'script',site.script_time-start)
    assert site.script_time-start < .65
    assert any(e['event']=='preview' and t<.65 for e,t in events)
    final=events[-1][0]['markdown']
    assert 'BLOCKING' in final and 'DEFERRED' in final

def check_actions(binary,url):
    from agent import session
    with session(binary,'--allow-private') as (_,call):
        def run(op,**args):
            result=json.loads(call("browser",None,op=op,**args)) if "url" not in args else json.loads(call("browser",args.pop("url"),op=op,**args))
            print(op, len(json.dumps(result)))
            assert 'private-value' not in str(result)
            return result
        snap=run("open",url=url)
        refs={row["role"]:row["ref"] for row in snap["elements"]}
        start=time.monotonic()
        update=run("act",revision=snap['revision'],actions=[
            dict(type='fill',ref=refs['textbox'],text='pen'),
            dict(type='select',ref=refs['combobox'],value='B'),
            dict(type='click',ref=refs['button']),
            dict(type='wait',text='Saved')
        ])
        print('batch ms', round(1000*(time.monotonic()-start),1))
        assert update['ok'] and len(update['changed'])==3
        assert run('find',query='Saved')['elements'][0]['ref']==refs['button']
        second=run('open',url=url,new_tab=True)
        assert not run('act',actions=[dict(type='click',ref=refs['button'])])['ok']
        run('close',tab=second['tab'])
        assert 'Details' in run('extract')['text']
        assert run('find',query='Saved')['elements'][0]['ref']==refs['button']
        assert run('act',actions=[dict(type='click',ref=refs['link'])])['url']==url+'next'

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',default='target/debug/mar')
    binary=Path(parser.parse_args().binary).resolve()
    with ThreadingHTTPServer(('127.0.0.1',0),Site) as site:
        threading.Thread(target=site.serve_forever,daemon=True).start()
        url=f'http://127.0.0.1:{site.server_port}/'
        check_stream(binary,url,site)
        check_actions(binary,url)
        site.shutdown()
