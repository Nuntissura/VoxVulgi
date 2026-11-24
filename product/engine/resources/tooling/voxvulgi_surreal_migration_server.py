"""Own the Windows SurrealDB subprocess used by first-launch migration."""

import ctypes
from ctypes import wintypes
import http.client
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
from time import monotonic, sleep


HOST = "127.0.0.1"
LOOPBACK = int.from_bytes(socket.inet_aton(HOST), "little")
NAMESPACE = "voxvulgi_trial"
DATABASE = "copy"
PIN_SHA256 = "150cf2138b0064dc85825b443e5a87d3bf9338a0e085d01fe09a00466576d595"
TCP_ROW = struct.Struct("<6I")


def _tcp_rows():
    get_table = ctypes.WinDLL("iphlpapi").GetExtendedTcpTable
    get_table.argtypes = (ctypes.c_void_p, ctypes.POINTER(wintypes.DWORD), wintypes.BOOL,
                          wintypes.ULONG, ctypes.c_int, wintypes.ULONG)
    get_table.restype = wintypes.DWORD
    size = wintypes.DWORD()
    error = get_table(None, ctypes.byref(size), False, socket.AF_INET, 5, 0)
    for _ in range(4):
        if error != 122:
            break
        data = ctypes.create_string_buffer(size.value)
        error = get_table(data, ctypes.byref(size), False, socket.AF_INET, 5, 0)
    if error:
        raise OSError("Could not inspect the owned SurrealDB loopback listener")
    count, = struct.unpack_from("<I", data)
    return (TCP_ROW.unpack_from(data, 4 + index * TCP_ROW.size) for index in range(count))


def _signal_owned_console(pid):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.AttachConsole.argtypes = (wintypes.DWORD,)
    kernel.GetConsoleProcessList.argtypes = (ctypes.POINTER(wintypes.DWORD), wintypes.DWORD)
    kernel.GetConsoleProcessList.restype = wintypes.DWORD
    kernel.SetConsoleCtrlHandler.argtypes = (ctypes.c_void_p, wintypes.BOOL)
    kernel.GenerateConsoleCtrlEvent.argtypes = (wintypes.DWORD, wintypes.DWORD)
    kernel.FreeConsole()
    if not kernel.AttachConsole(pid):
        raise OSError("Could not attach to the owned migration console")
    try:
        peers = (wintypes.DWORD * 2)()
        if kernel.GetConsoleProcessList(peers, 2) != 2 or set(peers) != {os.getpid(), pid}:
            raise OSError("Unexpected process on the owned migration console")
        if not kernel.SetConsoleCtrlHandler(None, True) or not kernel.GenerateConsoleCtrlEvent(0, 0):
            raise OSError("Could not signal the owned SurrealDB server to stop")
    finally:
        kernel.FreeConsole()


class MigrationServer:
    def __init__(self, cli, storage, temporary, credentials):
        self.cli = cli
        self.storage = storage
        self.temporary = temporary
        self.credentials = credentials
        self.process = None
        self.connection = None
        self.token = None
        self.port = None

    def __enter__(self):
        env = {key: value for key, value in os.environ.items()
               if not key.upper().startswith("SURREAL_") and key.upper() not in ("TEMP", "TMP")}
        env.update(TEMP=str(self.temporary), TMP=str(self.temporary))
        if not self.storage.exists():
            env.update(SURREAL_USER=self.credentials["user"], SURREAL_PASS=self.credentials["password"])
        # The server inherits "ignore CTRL+C" from a launcher that started the app in a new process
        # group; it would then ignore the graceful stop and the migration could never finish.
        if not ctypes.WinDLL("kernel32").SetConsoleCtrlHandler(None, False):
            raise RuntimeError("Could not enable the owned SurrealDB server's graceful stop")
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = subprocess.SW_HIDE
        self.process = subprocess.Popen(
            [str(self.cli), "start", "surrealkv:surrealkv", f"--bind={HOST}:0",
             f"--default-namespace={NAMESPACE}", f"--default-database={DATABASE}",
             f"--temporary-directory={self.temporary}", "--deny-guests", "--deny-net", "--log=error"],
            cwd=self.storage.parent, env=env, startupinfo=startup, creationflags=subprocess.CREATE_NEW_CONSOLE,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        try:
            deadline = monotonic() + 45
            while self.process.poll() is None and monotonic() < deadline:
                listeners = [(address, socket.ntohs(port & 65535))
                             for state, address, port, _, _, pid in _tcp_rows()
                             if pid == self.process.pid and state == 2]
                if listeners:
                    if len(listeners) != 1 or listeners[0][0] != LOOPBACK:
                        raise RuntimeError("Unexpected owned SurrealDB TCP listener")
                    self.port = listeners[0][1]
                    break
                sleep(0.1)
            if self.port is None:
                raise RuntimeError("The owned migration database did not start")
            self.token = self._rpc("signin", [{"user": self.credentials["user"], "pass": self.credentials["password"]}])
            if not isinstance(self.token, str) or not self.token:
                raise RuntimeError("SurrealDB migration sign-in returned no token")
            self.query("INFO FOR DB")
            return self
        except BaseException:
            self._stop(graceful=False)
            raise

    def __exit__(self, kind, error, traceback):
        try:
            self._stop(graceful=True)
        except BaseException:
            self._stop(graceful=False)
            if error is None:
                raise

    def _stop(self, *, graceful):
        if self.connection is not None:
            self.connection.close()
        if self.process.poll() is None:
            if graceful:
                signal = subprocess.run(
                    [sys.executable, "-I", "-B", str(Path(__file__).resolve()), str(self.process.pid)],
                    creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
                    capture_output=True, timeout=12,
                )
                if signal.returncode != 0:
                    raise RuntimeError("The owned SurrealDB console shutdown helper failed")
            else:
                self.process.kill()
        try:
            exit_code = self.process.wait(timeout=180 if graceful else 20)
        except subprocess.TimeoutExpired:
            raise RuntimeError("The owned migration database did not finish flushing its store") from None
        if graceful and exit_code != 0:
            raise RuntimeError("The owned migration database did not shut down cleanly")

    def _connect(self):
        self.connection = http.client.HTTPConnection(HOST, self.port, timeout=300)
        self.connection.connect()
        client_port = self.connection.sock.getsockname()[1]
        deadline = monotonic() + 2
        while self.process.poll() is None and monotonic() < deadline:
            if any(state == 5 and local == remote == LOOPBACK and pid == self.process.pid
                   and socket.ntohs(port & 65535) == self.port
                   and socket.ntohs(peer & 65535) == client_port
                   for state, local, port, remote, peer, pid in _tcp_rows()):
                return
            sleep(0.02)
        self.connection.close()
        raise RuntimeError("Migration HTTP socket does not belong to the owned SurrealDB server")

    def _rpc(self, method, params):
        if self.process.poll() is not None:
            raise RuntimeError("The owned migration database exited")
        try:
            if self.connection is None or self.connection.sock is None:
                self._connect()
            headers = {"Accept": "application/json", "Content-Type": "application/json",
                       "Surreal-NS": NAMESPACE, "Surreal-DB": DATABASE}
            if self.token is not None:
                headers["Authorization"] = f"Bearer {self.token}"
            body = json.dumps({"id": 1, "method": method, "params": params}, ensure_ascii=False,
                              allow_nan=False, separators=(",", ":")).encode("utf-8")
            self.connection.request("POST", "/rpc", body, headers)
            response = self.connection.getresponse()
            payload = json.loads(response.read())
            if response.status != 200 or "error" in payload:
                raise RuntimeError(f"Owned SurrealDB {method} failed (HTTP {response.status})")
            return payload["result"]
        except (OSError, ValueError, KeyError, http.client.HTTPException) as error:
            self.connection.close()
            raise RuntimeError(f"Owned SurrealDB {method} response failed") from error

    def query(self, sql, params=None):
        statements = self._rpc("query", [sql, {} if params is None else params])
        for index, statement in enumerate(statements, start=1):
            if statement["status"] != "OK":
                raise RuntimeError(f"Owned SurrealDB query rejected statement {index}")
        return [statement["result"] for statement in statements]


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(1)
    _signal_owned_console(int(sys.argv[1]))
