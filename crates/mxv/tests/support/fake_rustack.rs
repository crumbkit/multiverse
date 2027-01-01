//! A minimal fake `rustack` 0.12.2 server for end-to-end tests that need
//! `mxv-aws` to accept DynamoDB provisioning and `DescribeTable` without an
//! installed host binary.

#![expect(
    clippy::disallowed_methods,
    reason = "the test helper reads and writes fixture files and starts test processes"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

/// A self-contained Python 3 HTTP server pretending to be `rustack 0.12.2`.
const SCRIPT: &str = r#"#!/usr/bin/env python3
import http.server
import json
import os
import signal
import sys

if len(sys.argv) > 1 and sys.argv[1] == "--version":
    print("rustack 0.12.2")
    sys.exit(0)

host, port_str = os.environ["GATEWAY_LISTEN"].rsplit(":", 1)
tables = {}
ttls = {}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def respond(self, status, body):
        raw = json.dumps(body).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        if self.path == "/_localstack/health":
            self.respond(200, {"ready": True, "version": "0.12.2"})
        else:
            self.respond(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length).decode("utf-8") or "{}")
        target = self.headers.get("X-Amz-Target", "")
        if target == "DynamoDB_20120810.CreateTable":
            name = body["TableName"]
            if name in tables:
                self.respond(400, {
                    "__type": "com.amazonaws.dynamodb.v20120810#ResourceInUseException",
                    "Message": f"Table already exists: {name}",
                })
            else:
                tables[name] = body
                self.respond(200, {"TableDescription": body})
        elif target == "DynamoDB_20120810.DescribeTable":
            name = body["TableName"]
            if name in tables:
                self.respond(200, {"Table": tables[name]})
            else:
                self.respond(400, {
                    "__type": "com.amazonaws.dynamodb.v20120810#ResourceNotFoundException",
                    "Message": f"Requested resource not found: Table: {name} not found",
                })
        elif target == "DynamoDB_20120810.DescribeTimeToLive":
            name = body["TableName"]
            if name in ttls:
                self.respond(200, {"TimeToLiveDescription": {"TimeToLiveStatus": "ENABLED", "AttributeName": ttls[name]}})
            else:
                self.respond(200, {"TimeToLiveDescription": {"TimeToLiveStatus": "DISABLED"}})
        elif target == "DynamoDB_20120810.UpdateTimeToLive":
            spec = body["TimeToLiveSpecification"]
            if spec.get("Enabled"):
                ttls[body["TableName"]] = spec["AttributeName"]
            self.respond(200, {"TimeToLiveSpecification": spec})
        else:
            self.respond(200, {})

def stop(_signum, _frame):
    sys.exit(0)

signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGINT, stop)

class Server(http.server.HTTPServer):
    allow_reuse_address = True

Server((host, int(port_str)), Handler).serve_forever()
"#;

/// Writes the fake `rustack` executable into `bin`.
pub(crate) fn install(bin: &Path) {
    fs::create_dir_all(bin).unwrap();
    let path = bin.join("rustack");
    fs::write(&path, SCRIPT).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}
