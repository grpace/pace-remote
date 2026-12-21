// Package node is Pace Remote's built-in Tailscale node: a tailnet device
// that lives inside Pace Remote and carries only Pace Remote's traffic, for
// a person who has no Tailscale app (or wants this app to be its own
// device). It is tsnet, Tailscale's own embeddable node, with three things
// around it:
//
//   - a control port on loopback, one line of JSON a request, which the
//     Rust programs hold open for as long as they use the node;
//   - relays, which carry the programs' own sockets onto the tailnet (UDP
//     for the stream, TCP for SSH) and tell them each caller's tailnet
//     address, so the host asks WhoIs about the real caller;
//   - tsnet's loopback server, which gives the same LocalAPI the Tailscale
//     app gives (status, WhoIs) and a SOCKS5 proxy for outgoing TCP.
//
// Nothing here decides who may connect. That is the fleet's signed list,
// checked by the Rust programs at both ends of every connection.
//
// The approach is NomadVNC's go-core (Apache-2.0, the same author).
package node

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/envknob"
	"tailscale.com/feature/buildfeatures"
	"tailscale.com/tsnet"
)

// File is where a running node says how to reach its control port, in the
// tailnet folder. Only its owner can read it.
const File = "node.json"

// Guard is the environment variable that keeps a trial run off a person's
// own things (crates/pace-network/src/standin.rs). Under it the node signs in
// only to a control server that was named.
const Guard = "PACE_STANDIN_ONLY"

// Node is one built-in node and its control port.
type Node struct {
	dir   string
	token string
	ln    net.Listener

	mu        sync.Mutex
	server    *tsnet.Server
	unmark    context.CancelFunc // ends keepMarked
	local     *local.Client
	control   string
	api       string
	apiCred   string
	socksCred string
	holders   int
	held      chan struct{}

	// The owner's way in, when a system service holds this node (door.go).
	door        Door
	doorToken   string
	doorLn      net.Listener
	doorServing *doorServing

	// OnQuit ends the program that serves this node, for the `quit`
	// request. A phone's app, which is that program, leaves it nil.
	OnQuit func()
}

// Where is what node.json holds.
type Where struct {
	PID     int    `json:"pid"`
	Control string `json:"control"`
	Token   string `json:"token"`
}

func secret(bytes int) (string, error) {
	raw := make([]byte, bytes)
	if _, err := rand.Read(raw); err != nil {
		return "", err
	}
	return hex.EncodeToString(raw), nil
}

// Open starts the control port for the node kept in dir and writes
// node.json. The node itself stays down until a program asks for it: a
// person who never signed in makes no contact with any control server.
func Open(dir string) (*Node, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	token, err := secret(16)
	if err != nil {
		return nil, err
	}
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	n := &Node{dir: dir, token: token, ln: ln, held: make(chan struct{}, 1)}
	where, _ := json.Marshal(Where{PID: os.Getpid(), Control: ln.Addr().String(), Token: token})
	// Written whole, then moved into place: a program never reads half.
	tmp := filepath.Join(dir, File+".new")
	if err := os.WriteFile(tmp, where, 0o600); err != nil {
		ln.Close()
		return nil, err
	}
	if err := os.Rename(tmp, filepath.Join(dir, File)); err != nil {
		ln.Close()
		return nil, err
	}
	return n, nil
}

// Healthy reports whether this node's control port is still accepting
// connections and node.json still points at it. On mobile (especially iOS
// after backgrounding), the OS can reclaim listening sockets while the
// process stays alive; this lets Start detect and recreate a dead listener.
func (n *Node) Healthy() bool {
	if n == nil || n.ln == nil {
		return false
	}
	addr := n.ln.Addr().String()
	conn, err := net.DialTimeout("tcp4", addr, 500*time.Millisecond)
	if err != nil {
		return false
	}
	conn.Close()
	data, err := os.ReadFile(filepath.Join(n.dir, File))
	if err != nil {
		return false
	}
	var where Where
	if json.Unmarshal(data, &where) != nil {
		return false
	}
	return where.Control == addr
}

// Serve answers programs until the control port closes.
func (n *Node) Serve() {
	for {
		conn, err := n.ln.Accept()
		if err != nil {
			return
		}
		go n.serve(conn)
	}
}

// Close stops the node and its control port, and takes node.json away.
func (n *Node) Close() {
	n.ln.Close()
	n.forgetWhere()
	n.closeDoor()
	n.mu.Lock()
	defer n.mu.Unlock()
	n.downLocked()
}

// Abandon closes the control port and node.json now, and the node in the
// background: for one replaced by a new node in the same folder, whose
// node.json must stay.
func (n *Node) Abandon() {
	n.ln.Close()
	n.forgetWhere()
	go func() {
		n.closeDoor()
		n.mu.Lock()
		defer n.mu.Unlock()
		n.downLocked()
	}()
}

// forgetWhere takes node.json away if it still names this node: a node
// started since in the same folder keeps its own.
func (n *Node) forgetWhere() {
	path := filepath.Join(n.dir, File)
	data, err := os.ReadFile(path)
	if err != nil {
		return
	}
	var where Where
	if json.Unmarshal(data, &where) == nil && where.Token != n.token {
		return
	}
	os.Remove(path)
}

// Unheld returns once no program has held the node for `grace`, having
// waited `first` for the first one.
func (n *Node) Unheld(first, grace time.Duration) {
	wait := first
	for {
		select {
		case <-n.held:
		case <-time.After(wait):
			n.mu.Lock()
			holders := n.holders
			n.mu.Unlock()
			if holders == 0 {
				return
			}
		}
		wait = grace
	}
}

func (n *Node) hold(by int) {
	n.mu.Lock()
	n.holders += by
	n.mu.Unlock()
	select {
	case n.held <- struct{}{}:
	default:
	}
}

type request struct {
	Op    string `json:"op"`
	Token string `json:"token,omitempty"`
	// up
	Control  string `json:"control,omitempty"`
	Hostname string `json:"hostname,omitempty"`
	AuthKey  string `json:"authkey,omitempty"`
	// udp, tcp
	Port int    `json:"port,omitempty"`
	Peer string `json:"peer,omitempty"`
	To   string `json:"to,omitempty"`
	// close
	ID int `json:"id,omitempty"`
}

type response struct {
	OK    bool   `json:"ok"`
	Error string `json:"error,omitempty"`
	// state, up
	Up        bool   `json:"up"`
	SignedIn  bool   `json:"signed_in"`
	API       string `json:"api,omitempty"`
	APICred   string `json:"api_cred,omitempty"`
	SocksCred string `json:"socks_cred,omitempty"`
	// Where the proxy is, when it is not at API (the door's).
	Socks string `json:"socks,omitempty"`
	// udp, tcp
	ID    int    `json:"id,omitempty"`
	Relay string `json:"relay,omitempty"`
	Token string `json:"token,omitempty"`
	Addr  string `json:"addr,omitempty"`
}

// serve answers one program. What it opened closes when it goes.
func (n *Node) serve(conn net.Conn) {
	defer conn.Close()
	lines := bufio.NewScanner(conn)
	lines.Buffer(make([]byte, 0, 4096), 64*1024)
	out := json.NewEncoder(conn)

	// The first line proves the program could read node.json.
	conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if !lines.Scan() {
		return
	}
	var hello request
	if json.Unmarshal(lines.Bytes(), &hello) != nil || hello.Op != "hello" {
		out.Encode(response{Error: "this is not a program that may use the node"})
		return
	}
	// The door's token opens less than the node's own (door.go).
	door := n.doorToken != "" && same(hello.Token, n.doorToken)
	if !door && !same(hello.Token, n.token) {
		out.Encode(response{Error: "this is not a program that may use the node"})
		return
	}
	conn.SetReadDeadline(time.Time{})
	out.Encode(response{OK: true})

	n.hold(1)
	defer n.hold(-1)
	opened := map[int]func(){}
	next := 0
	defer func() {
		for _, stop := range opened {
			stop()
		}
	}()

	for lines.Scan() {
		var req request
		if err := json.Unmarshal(lines.Bytes(), &req); err != nil {
			out.Encode(response{Error: "not a request: " + err.Error()})
			continue
		}
		var resp response
		var err error
		if door && !doorMay(req.Op) {
			how := "`sudo pace tailnet " + req.Op + "`"
			if runtime.GOOS == "windows" {
				how = "`pace tailnet " + req.Op + "` from a prompt run as administrator"
			}
			out.Encode(response{Error: "this computer's system service keeps its Tailscale. " +
				"An administrator can change it: " + how})
			continue
		}
		switch req.Op {
		case "state":
			resp = n.state(door)
		case "up":
			resp, err = n.up(req, door)
		case "down":
			n.mu.Lock()
			n.downLocked()
			n.mu.Unlock()
			resp = n.state(door)
		case "sign-in":
			err = n.signIn()
			resp = n.state(door)
		case "sign-out":
			err = n.signOut()
			resp = n.state(door)
		case "forget":
			err = n.forget()
			resp = n.state(door)
		case "quit":
			if n.OnQuit == nil {
				err = errors.New("this node is not a program of its own")
				break
			}
			// Answered first: the program asking waits for the word.
			out.Encode(response{OK: true})
			n.OnQuit()
			return
		case "udp":
			var stop func()
			resp, stop, err = n.udp(req)
			if err == nil {
				next++
				resp.ID = next
				opened[next] = stop
			}
		case "tcp":
			var stop func()
			resp, stop, err = n.tcp(req)
			if err == nil {
				next++
				resp.ID = next
				opened[next] = stop
			}
		case "close":
			if stop, ok := opened[req.ID]; ok {
				stop()
				delete(opened, req.ID)
			}
		default:
			err = fmt.Errorf("no such request: %q", req.Op)
		}
		if err != nil {
			resp = response{Error: err.Error()}
		} else {
			resp.OK = true
		}
		if out.Encode(resp) != nil {
			return
		}
	}
}

func (n *Node) stateDir() string { return filepath.Join(n.dir, "state") }

// doorMay says which requests the owner's programs may make of a node a
// system service holds: everything that uses the tailnet, and bringing a
// node that waits for it through signing in. Never what ends this device's
// place on the tailnet.
func doorMay(op string) bool {
	switch op {
	case "state", "up", "sign-in", "udp", "tcp", "close":
		return true
	}
	return false
}

func same(a, b string) bool {
	return subtle.ConstantTimeCompare([]byte(a), []byte(b)) == 1
}

func (n *Node) state(door bool) response {
	n.mu.Lock()
	defer n.mu.Unlock()
	return n.stateLocked(door)
}

func (n *Node) stateLocked(door bool) response {
	out := response{Up: n.server != nil, SignedIn: n.hasIdentity()}
	switch {
	case door && n.doorServing != nil:
		// The door's own local API and proxy, never the node's.
		out.API = n.doorServing.api.Addr().String()
		out.APICred = n.doorServing.apiCred
		out.Socks = n.doorServing.socks.Addr().String()
		out.SocksCred = n.doorServing.socksCred
	case !door:
		out.API, out.APICred, out.SocksCred = n.api, n.apiCred, n.socksCred
	}
	return out
}

// up brings the node onto the tailnet: as the identity it has, or, with
// none, as far as a sign-in page (or an auth key) takes it.
func (n *Node) up(req request, door bool) (response, error) {
	n.mu.Lock()
	defer n.mu.Unlock()
	control, hostname := strings.TrimSpace(req.Control), req.Hostname
	identity := n.hasIdentity()
	if door && identity {
		// A node that has signed in stays on its tailnet whatever a door
		// names.
		kept := n.readSettings()
		control = n.keptControl(kept)
		if name, _ := kept["hostname"].(string); name != "" {
			hostname = name
		}
	}
	// Still waiting for a sign-in, at a control server that has since been
	// corrected: it starts again there, and stops asking the old one.
	moved := n.server != nil && !identity && control != n.control
	if os.Getenv(Guard) != "" && control == "" && (n.server == nil || moved) {
		return response{}, fmt.Errorf("%s is set, so the built-in node will not sign in to "+
			"Tailscale's own service. Name a control server of your own (a headscale): "+
			"`pace tailnet control URL`", Guard)
	}
	if moved {
		n.downLocked()
	}
	// One that has not signed in is signed in where the owner chose, which
	// is kept for the service to come back to.
	if door && !identity && (n.server == nil || req.AuthKey != "") {
		if err := n.rememberSignIn(control, hostname); err != nil {
			return response{}, err
		}
	}
	if n.server != nil {
		if req.AuthKey == "" {
			return n.stateLocked(door), nil
		}
		// A key was brought to a node that is up: only one that still
		// waits to be signed in takes it, by starting again with it.
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		status, err := n.local.StatusWithoutPeers(ctx)
		cancel()
		if err == nil && status.BackendState == "Running" {
			return n.stateLocked(door), nil
		}
		n.downLocked()
	}
	// Tailscale's peer API (Taildrop and the like, none of which Pace Remote
	// uses) listens on a real TCP port of this computer, on every interface
	// on macOS and Windows. A build that still has it does not start.
	if buildfeatures.HasPeerAPIServer {
		return response{}, errors.New("this pace-tailnet was built with Tailscale's peer API, " +
			"which opens a TCP port on the computer's own network. " +
			"Build it with scripts/build-tailnet.sh (the tag ts_omit_peerapiserver)")
	}
	// The node sends Tailscale no logs: what it does is nobody's business
	// but its owner's, and this is not Tailscale's own client to support.
	envknob.SetNoLogsNoSupport()
	if err := os.MkdirAll(n.stateDir(), 0o700); err != nil {
		return response{}, err
	}
	// Where the node's own log state goes, said outright: on a phone
	// Tailscale's code finds no folder by itself and stops the program.
	// (Nothing is uploaded from it; see above.)
	if os.Getenv("TS_LOGS_DIR") == "" {
		os.Setenv("TS_LOGS_DIR", n.stateDir())
	}
	server := &tsnet.Server{
		Dir:        n.stateDir(),
		Hostname:   hostname,
		ControlURL: control,
		AuthKey:    req.AuthKey,
		UserLogf:   func(string, ...any) {},
	}
	if err := server.Start(); err != nil {
		server.Close()
		return response{}, err
	}
	api, socksCred, apiCred, err := server.Loopback()
	if err != nil {
		server.Close()
		return response{}, err
	}
	lc, err := server.LocalClient()
	if err != nil {
		server.Close()
		return response{}, err
	}
	if n.doorToken != "" {
		serving, err := openDoorServing(server, lc)
		if err != nil {
			server.Close()
			return response{}, err
		}
		n.doorServing = serving
	}
	n.server, n.local, n.control = server, lc, control
	marking, unmark := context.WithCancel(context.Background())
	n.unmark = unmark
	go keepMarked(marking, server)
	n.api, n.apiCred, n.socksCred = api, apiCred, socksCred
	return n.stateLocked(door), nil
}

func (n *Node) downLocked() {
	if n.doorServing != nil {
		n.doorServing.close()
		n.doorServing = nil
	}
	if n.server != nil {
		n.unmark()
		n.server.Close()
	}
	n.server, n.local = nil, nil
	n.api, n.apiCred, n.socksCred = "", "", ""
}

func (n *Node) client() (*local.Client, error) {
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.local == nil {
		return nil, errors.New("the built-in node is not running")
	}
	return n.local, nil
}

// signIn asks the control server for a sign-in page. Its address then
// shows in the node's status (AuthURL); nothing here opens it.
func (n *Node) signIn() error {
	lc, err := n.client()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := lc.StartLoginInteractive(ctx); err != nil && !strings.Contains(err.Error(), "already") {
		return err
	}
	return nil
}

func (n *Node) signOut() error {
	lc, err := n.client()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	return lc.Logout(ctx)
}

// forget stops the node and deletes its identity, so the next sign-in is
// a new device on the tailnet: for a node whose key was revoked.
func (n *Node) forget() error {
	n.mu.Lock()
	defer n.mu.Unlock()
	n.downLocked()
	return os.RemoveAll(n.stateDir())
}
