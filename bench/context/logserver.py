"""OpenAI-compatible server that records every chat request body and answers with a short final text (no tool calls).
Usage: python logserver.py <port> <out_dir>"""
import json, os, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
OUT = sys.argv[2]
os.makedirs(OUT, exist_ok=True)
N = [0]
MODEL = "qwen4-35b"


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, obj):
        b = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        self._send(200, {"object": "list", "data": [{"id": MODEL, "object": "model", "owned_by": "local"}]})

    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        body = self.rfile.read(n)
        N[0] += 1
        with open(os.path.join(OUT, f"req{N[0]:02d}_{self.path.strip('/').replace('/', '_')}.json"), "wb") as f:
            f.write(body)
        try:
            req = json.loads(body)
        except Exception:
            req = {}
        text = "OK."
        if req.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            def ev(d):
                self.wfile.write(f"data: {json.dumps(d)}\n\n".encode())
            base = {"id": "c1", "object": "chat.completion.chunk", "created": int(time.time()), "model": MODEL}
            ev({**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": None}]})
            ev({**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        else:
            self._send(200, {"id": "c1", "object": "chat.completion", "created": int(time.time()), "model": MODEL,
                             "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
                             "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})


ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
