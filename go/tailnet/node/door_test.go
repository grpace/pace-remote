//go:build !windows

package node

import (
	"bufio"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// openDoor runs a node that was never brought up, with a door for uid.
func openDoor(t *testing.T, uid int) (*Node, string) {
	t.Helper()
	// A socket's path has a short limit, and t.TempDir's can pass it.
	dir, err := os.MkdirTemp("", "door")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	n, err := Open(filepath.Join(dir, "t"))
	if err != nil {
		t.Fatal(err)
	}
	socket := filepath.Join(dir, "s")
	if err := n.OpenDoor(Door{Socket: socket, UID: uid}); err != nil {
		t.Fatal(err)
	}
	go n.Serve()
	t.Cleanup(n.Close)
	return n, socket
}

func knock(t *testing.T, socket string) map[string]any {
	t.Helper()
	conn, err := net.Dial("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	line, err := bufio.NewReader(conn).ReadString('\n')
	if err != nil {
		t.Fatal(err)
	}
	var said map[string]any
	if err := json.Unmarshal([]byte(line), &said); err != nil {
		t.Fatal(err)
	}
	return said
}

// The door answers the one account it was opened for, and tells anyone else
// nothing of where the node is.
func TestDoorAnswersOnlyItsAccount(t *testing.T) {
	_, socket := openDoor(t, os.Getuid()+1)
	said := knock(t, socket)
	if said["token"] != nil || said["control"] != nil || said["error"] == nil {
		t.Fatalf("another account was told %v", said)
	}
	_, socket = openDoor(t, os.Getuid())
	said = knock(t, socket)
	if said["token"] == nil || said["control"] == nil {
		t.Fatalf("its own account was told %v", said)
	}
}

// The door stays open until its caller has checked who answered: macOS
// names the other end of a Unix socket only while that end is open.
func TestDoorWaitsForThePeerCheck(t *testing.T) {
	_, socket := openDoor(t, os.Getuid())
	conn, err := net.Dial("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	time.Sleep(100 * time.Millisecond)
	if uid, err := peerUID(conn); err != nil || uid != os.Getuid() {
		t.Fatalf("who answered at the door: %d, %v", uid, err)
	}
}

// Under the guard a node reaches only a control server that was named: not
// from a node that is down, and not by moving one that waits for a sign-in.
func TestGuardNamesTheControlServer(t *testing.T) {
	t.Setenv(Guard, "1")
	n, _ := openDoor(t, os.Getuid())
	if _, err := n.up(request{Hostname: "rig"}, false); err == nil {
		t.Fatal("a node came up with no control server named")
	}
	if n.server != nil {
		t.Fatal("the refused node is running")
	}
}

// What comes in by the door can use the tailnet, and cannot end this
// device's place on it or stop the node.
func TestDoorTokenOpensLess(t *testing.T) {
	n, socket := openDoor(t, os.Getuid())
	quit := false
	n.OnQuit = func() { quit = true }
	said := knock(t, socket)
	if said["token"] == n.token {
		t.Fatal("the door gave out the node's own token")
	}
	conn, err := net.Dial("tcp", said["control"].(string))
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	lines := bufio.NewReader(conn)
	ask := func(request string) response {
		t.Helper()
		fmt.Fprintln(conn, request)
		line, err := lines.ReadString('\n')
		if err != nil {
			t.Fatal(err)
		}
		var r response
		if err := json.Unmarshal([]byte(line), &r); err != nil {
			t.Fatal(err)
		}
		return r
	}
	if r := ask(fmt.Sprintf(`{"op":"hello","token":%q}`, said["token"])); !r.OK {
		t.Fatalf("the door's token was refused: %s", r.Error)
	}
	if r := ask(`{"op":"state"}`); !r.OK || r.APICred != "" || r.SocksCred != "" {
		t.Fatalf("state through the door: %+v", r)
	}
	for _, op := range []string{"sign-out", "forget", "down", "quit"} {
		if r := ask(fmt.Sprintf(`{"op":%q}`, op)); r.OK {
			t.Errorf("the door was let %s", op)
		}
	}
	if quit {
		t.Error("the door stopped the node")
	}
}

// The door's local API needs its credential, and answers reads of three
// paths: never one that changes the node or reads more of it.
func TestDoorAPIAnswersOnlyReads(t *testing.T) {
	handler := doorHandler(nil, "cred")
	code := func(method, path, password, sec string) int {
		r := httptest.NewRequest(method, path, nil)
		if password != "" {
			r.Header.Set("Authorization", "Basic "+
				base64.StdEncoding.EncodeToString([]byte(":"+password)))
		}
		if sec != "" {
			r.Header.Set("Sec-Tailscale", sec)
		}
		w := httptest.NewRecorder()
		handler.ServeHTTP(w, r)
		return w.Code
	}
	for _, c := range [][4]string{
		{http.MethodGet, "/localapi/v0/status", "", "localapi"},
		{http.MethodGet, "/localapi/v0/status", "wrong", "localapi"},
		{http.MethodGet, "/localapi/v0/status", "cred", ""},
		{http.MethodPost, "/localapi/v0/status", "cred", "localapi"},
		{http.MethodPost, "/localapi/v0/logout", "cred", "localapi"},
		{http.MethodGet, "/localapi/v0/logout", "cred", "localapi"},
		{http.MethodPatch, "/localapi/v0/prefs", "cred", "localapi"},
		{http.MethodGet, "/localapi/v0/bugreport", "cred", "localapi"},
		{http.MethodGet, "/localapi/v0/status/../logout", "cred", "localapi"},
	} {
		if got := code(c[0], c[1], c[2], c[3]); got != http.StatusForbidden {
			t.Errorf("%s %s with %q: %d", c[0], c[1], c[2], got)
		}
	}
}

// A node that only reached a sign-in page has no identity, so its control
// server may still be corrected. One that signed in, or whose state cannot
// be read, is never moved.
func TestHasIdentity(t *testing.T) {
	n := &Node{dir: t.TempDir()}
	if n.hasIdentity() {
		t.Fatal("no state file")
	}
	if err := os.MkdirAll(n.stateDir(), 0o700); err != nil {
		t.Fatal(err)
	}
	profiles := func(text string) string {
		return base64.StdEncoding.EncodeToString([]byte(text))
	}
	for state, want := range map[string]bool{
		`{"_machinekey":"AA=="}`: false,
		fmt.Sprintf(`{"_profiles":%q}`, profiles(`{"a":{"NodeID":""}}`)):   false,
		fmt.Sprintf(`{"_profiles":%q}`, profiles(`{"a":{"NodeID":"n1"}}`)): true,
		`{"_profiles":"not base64!"}`:                                      true,
		`not json`:                                                         true,
	} {
		path := filepath.Join(n.stateDir(), "tailscaled.state")
		if err := os.WriteFile(path, []byte(state), 0o600); err != nil {
			t.Fatal(err)
		}
		if got := n.hasIdentity(); got != want {
			t.Errorf("%s: %v", strings.TrimSpace(state), got)
		}
	}
}
