"""Stand-ins for the delivery test. The first argument says which one to be.

git    a Git server over HTTP for the repositories in /git
model  an OpenAI-compatible model that answers with its system prompt. "bad" fails until /repair is
       called, "slow" takes a second
users  sends conversations to $AGENT, $RATE each second, and prints how each ended
ask    sends one conversation to the agent in the second argument and prints the answer
signin makes sessions at the agent in the second argument without a token, with a wrong and with the
       right one, and prints the three status codes
"""

import json
import os
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def answer(self, status, headers, body):
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Git(Handler):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        body = self.body()
        env = dict(
            os.environ,
            GIT_PROJECT_ROOT="/git",
            GIT_HTTP_EXPORT_ALL="1",
            GIT_CONFIG_COUNT="1",
            GIT_CONFIG_KEY_0="safe.directory",
            GIT_CONFIG_VALUE_0="*",
            GIT_PROTOCOL=self.headers.get("Git-Protocol", ""),
            HTTP_CONTENT_ENCODING=self.headers.get("Content-Encoding", ""),
            PATH_INFO=path,
            QUERY_STRING=query,
            REQUEST_METHOD=self.command,
            CONTENT_TYPE=self.headers.get("Content-Type", ""),
            CONTENT_LENGTH=str(len(body)),
        )
        out = subprocess.run(["git", "http-backend"], input=body, env=env, stdout=subprocess.PIPE)
        head, _, content = out.stdout.partition(b"\r\n\r\n")
        headers = [line.split(": ", 1) for line in head.decode().split("\r\n") if line]
        status = [value for name, value in headers if name == "Status"] or ["200"]
        rest = [(name, value) for name, value in headers if name != "Status"]
        self.answer(int(status[0].split()[0]), rest, content)

    do_POST = do_GET


class Model(Handler):
    repaired = False

    def do_GET(self):
        self.answer(200, [], b"ok")

    def do_POST(self):
        request = json.loads(self.body() or b"{}")
        if self.path == "/repair":
            Model.repaired = True
            return self.answer(200, [], b"ok")
        model = request.get("model")
        time.sleep(1 if model == "slow" else 0.05)
        as_json = [("Content-Type", "application/json")]
        if model == "bad" and not Model.repaired:
            # The client does not try a 400 again.
            return self.answer(400, as_json, b'{"error":{"message":"broken for the test"}}')
        system = [m["content"] for m in request["messages"] if m["role"] in ("system", "developer")]
        # The first ones are gadk's own.
        text = json.dumps(system)
        usage = {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        reply = {"id": "a", "object": "chat.completion", "created": 1, "model": model}
        message = {"role": "assistant", "content": text[-200:]}
        choice = {"index": 0, "finish_reason": "stop"}
        if request.get("stream"):
            reply |= {"object": "chat.completion.chunk", "usage": usage}
            reply["choices"] = [choice | {"delta": message}]
            data = f"data: {json.dumps(reply)}\n\ndata: [DONE]\n\n"
            return self.answer(200, [("Content-Type", "text/event-stream")], data.encode())
        reply |= {"choices": [choice | {"message": message}], "usage": usage}
        self.answer(200, as_json, json.dumps(reply).encode())


def post(url, body):
    # The fixed token of crates/runtime/examples/test_server.rs.
    headers = {"Content-Type": "application/json", "Authorization": "Bearer test-only"}
    request = urllib.request.Request(url, json.dumps(body).encode(), headers)
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def ask(url):
    """One conversation, on connections of its own, so that every pod gets a share of them."""
    session = uuid.uuid4().hex
    post(f"{url}/apps/bot/users/test/sessions/{session}", {})
    message = {"role": "user", "parts": [{"text": "hi"}]}
    run = {"appName": "bot", "userId": "test", "sessionId": session, "newMessage": message}
    events = post(f"{url}/run", run)
    texts = [p.get("text", "") for e in events for p in (e.get("content") or {}).get("parts") or []]
    if not any(texts):
        raise ValueError("no text")
    return " ".join(texts)


def signin(url):
    """The same request each time, so that only the token can make the difference."""
    for token in (None, "Bearer wrong", "Bearer test-only"):
        headers = {"Content-Type": "application/json"} | ({"Authorization": token} if token else {})
        session = f"{url}/apps/bot/users/test/sessions/{uuid.uuid4().hex}"
        try:
            with urllib.request.urlopen(urllib.request.Request(session, b"{}", headers), timeout=30) as r:
                yield r.status
        except urllib.error.HTTPError as e:
            yield e.code


def users():
    threads = 8
    # So that they do not all ask at once.
    pause = threads / float(os.environ["RATE"])

    def user(number):
        time.sleep(pause * number / threads)
        while True:
            start = time.time()
            try:
                line = f"ok {ask(os.environ['AGENT'])[-60:]!r}"
            except Exception as e:
                line = f"error {e}"
            print(line, flush=True)
            time.sleep(max(0, pause - (time.time() - start)))

    for number in range(threads):
        threading.Thread(target=user, args=[number]).start()


match sys.argv[1]:
    case "git":
        ThreadingHTTPServer(("", 8000), Git).serve_forever()
    case "model":
        ThreadingHTTPServer(("", 8000), Model).serve_forever()
    case "users":
        users()
    case "ask":
        print(ask(sys.argv[2]))
    case "signin":
        print(*signin(sys.argv[2]))
