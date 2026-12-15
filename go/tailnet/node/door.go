package node

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/net/socks5"
	"tailscale.com/tsnet"
)

// Door is how the person a computer's system service was installed for
// reaches the node that service holds. The node's identity, its full
// control port and its local API stay with the service's account. The
// owner's programs (the app, a viewer, the `pace` command, their SSH
// helper) come in through this door and can use the tailnet as this device:
// open a port, connect out, read its status and ask who a caller is. They
// cannot read the identity, sign the node out, or move a node that is
// signed in to another tailnet.
//
// Who may come in is the system's word, not a secret in a shared place:
//
//   - On Linux and macOS, a Unix socket whose other end the kernel names.
//     Only UID is answered, with where the control port is and a token that
//     opens it as a door.
//   - On Windows, File: the same two values in a file in a folder whose
//     access list admits only that account, the system and administrators.
type Door struct {
	Socket string
	UID    int
	File   string
}

// doorServing is what the door has open while the node is up: a local API
// that answers only what a door may ask, and a SOCKS5 proxy of its own.
type doorServing struct {
	api, socks net.Listener
	apiCred    string
	socksCred  string
}

func (d *doorServing) close() {
	d.api.Close()
	d.socks.Close()
}

// OpenDoor starts answering the owner's programs. Call it after Open and
// before Serve; it does nothing for an empty Door.
func (n *Node) OpenDoor(d Door) error {
	if d.Socket == "" && d.File == "" {
		return nil
	}
	token, err := secret(16)
	if err != nil {
		return err
	}
	n.doorToken = token
	n.door = d
	where, _ := json.Marshal(Where{PID: os.Getpid(), Control: n.ln.Addr().String(), Token: token})
	if d.File != "" {
		// Written whole, then moved into place, so that it takes the
		// access list of the folder it is in and is never read half made.
		tmp := d.File + ".new"
		if err := os.WriteFile(tmp, where, 0o600); err != nil {
			return err
		}
		return os.Rename(tmp, d.File)
	}
	if err := os.Remove(d.Socket); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	ln, err := net.Listen("unix", d.Socket)
	if err != nil {
		return err
	}
	// Anyone may knock. The kernel then says who it is.
	if err := os.Chmod(d.Socket, 0o666); err != nil {
		ln.Close()
		return err
	}
	n.doorLn = ln
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				conn.SetDeadline(time.Now().Add(3 * time.Second))
				uid, err := peerUID(conn)
				if err != nil || uid != d.UID {
					fmt.Fprintln(conn, `{"error":"this computer's Tailscale is kept for the account its system service was installed for"}`)
				} else {
					conn.Write(append(where, '\n'))
				}
				// Held until the caller hangs up, or the deadline. The caller
				// checks who answered, and macOS stops naming the other end
				// of a Unix socket (ENOTCONN) the moment that end closes.
				io.Copy(io.Discard, conn)
			}()
		}
	}()
	return nil
}

func (n *Node) closeDoor() {
	if n.doorLn != nil {
		n.doorLn.Close()
	}
	if n.door.Socket != "" {
		os.Remove(n.door.Socket)
	}
	if n.door.File != "" {
		os.Remove(n.door.File)
	}
}

// openDoorServing starts what the door offers while the node is up.
func openDoorServing(server *tsnet.Server, lc *local.Client) (*doorServing, error) {
	apiCred, err := secret(16)
	if err != nil {
		return nil, err
	}
	socksCred, err := secret(16)
	if err != nil {
		return nil, err
	}
	api, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	socks, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		api.Close()
		return nil, err
	}
	d := &doorServing{api: api, socks: socks, apiCred: apiCred, socksCred: socksCred}
	go (&http.Server{
		Handler:           doorHandler(lc, apiCred),
		ReadHeaderTimeout: 5 * time.Second,
	}).Serve(api)
	proxy := &socks5.Server{
		Logf:     func(string, ...any) {},
		Dialer:   server.Dial,
		Username: "tsnet",
		Password: socksCred,
	}
	go proxy.Serve(socks)
	return d, nil
}

// doorPaths are all a door may ask the local API: reading, and of the
// preferences only the two the programs report on.
var doorPaths = map[string]bool{
	"/localapi/v0/status": true,
	"/localapi/v0/whois":  true,
	"/localapi/v0/prefs":  true,
}

func doorHandler(lc *local.Client, cred string) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, password, ok := r.BasicAuth()
		if !ok || !same(password, cred) || r.Header.Get("Sec-Tailscale") != "localapi" {
			http.Error(w, "this is not a program that may use the node", http.StatusForbidden)
			return
		}
		if r.Method != http.MethodGet || !doorPaths[r.URL.Path] {
			http.Error(w, "the system service keeps this", http.StatusForbidden)
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
		defer cancel()
		out, err := http.NewRequestWithContext(ctx, http.MethodGet,
			"http://local-tailscaled.sock"+r.URL.RequestURI(), nil)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		out.Header.Set("Sec-Tailscale", "localapi")
		res, err := lc.DoLocalRequest(out)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		defer res.Body.Close()
		if r.URL.Path == "/localapi/v0/prefs" && res.StatusCode == http.StatusOK {
			var prefs struct {
				AutoUpdate  json.RawMessage `json:",omitempty"`
				ForceDaemon bool
			}
			if err := json.NewDecoder(io.LimitReader(res.Body, 1<<20)).Decode(&prefs); err != nil {
				http.Error(w, err.Error(), http.StatusBadGateway)
				return
			}
			w.Header().Set("Content-Type", "application/json")
			json.NewEncoder(w).Encode(prefs)
			return
		}
		w.Header().Set("Content-Type", res.Header.Get("Content-Type"))
		w.WriteHeader(res.StatusCode)
		io.Copy(w, res.Body)
	})
}

// settingsFile is the folder's settings.json. The Rust programs own it; the
// node reads what it needs and, for a sign-in through the door, adds the
// control server and name it was given, leaving the rest as it was.
const settingsFile = "settings.json"

func (n *Node) readSettings() map[string]any {
	kept := map[string]any{}
	if text, err := os.ReadFile(filepath.Join(n.dir, settingsFile)); err == nil {
		json.Unmarshal(text, &kept)
	}
	return kept
}

func (n *Node) keptControl(kept map[string]any) string {
	control, _ := kept["control_url"].(string)
	return strings.TrimSpace(control)
}

// rememberSignIn keeps the control server and name a sign-in through the
// door used, so that the service brings the node back the same way after a
// restart.
func (n *Node) rememberSignIn(control, hostname string) error {
	kept := n.readSettings()
	if control == "" {
		delete(kept, "control_url")
	} else {
		kept["control_url"] = control
	}
	if own, err := os.Hostname(); err == nil && hostname != "" && hostname != own {
		kept["hostname"] = hostname
	}
	text, err := json.MarshalIndent(kept, "", "  ")
	if err != nil {
		return err
	}
	tmp := filepath.Join(n.dir, settingsFile+".new")
	if err := os.WriteFile(tmp, text, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(n.dir, settingsFile))
}

// hasIdentity reports whether the node has ever finished signing in: its
// state names a profile on a tailnet. A node that only got as far as a
// sign-in page has a state file and none. A state that cannot be read counts
// as signed in, so that a door never moves a node it cannot judge.
func (n *Node) hasIdentity() bool {
	text, err := os.ReadFile(filepath.Join(n.stateDir(), "tailscaled.state"))
	if errors.Is(err, os.ErrNotExist) {
		return false
	}
	if err != nil {
		return true
	}
	var state map[string]string
	if json.Unmarshal(text, &state) != nil {
		return true
	}
	encoded, ok := state["_profiles"]
	if !ok {
		return false
	}
	raw, err := base64.StdEncoding.DecodeString(encoded)
	if err != nil {
		return true
	}
	var profiles map[string]struct {
		NodeID string
	}
	if json.Unmarshal(raw, &profiles) != nil {
		return true
	}
	for _, profile := range profiles {
		if profile.NodeID != "" {
			return true
		}
	}
	return false
}
