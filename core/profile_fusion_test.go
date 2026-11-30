package core

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/metacubex/mihomo/config"
	C "github.com/metacubex/mihomo/constant"
)

const fusionFirst = `
proxies:
  - {name: hk, type: socks5, server: 127.0.0.1, port: 1080}
proxy-groups:
  - {name: select, type: select, include-all-proxies: true, filter: "^hk$"}
rule-providers:
  site: {type: inline, behavior: domain, payload: [first.example]}
sub-rules:
  sub: ["RULE-SET,site,select", "MATCH,DIRECT"]
rules:
  - "SUB-RULE,(NETWORK,TCP),sub"
  - "DOMAIN,first.example,select"
  - "MATCH,select"
  - "DOMAIN,unreachable.example,select"
dns:
  nameserver: ["https://1.1.1.1/dns-query#select"]
  nameserver-policy:
    "rule-set:site": ["https://1.1.1.1/dns-query#select"]
  fake-ip-filter-mode: blacklist
  fake-ip-filter: [first.example]
`

const fusionSecond = `
proxies:
  - {name: hk, type: socks5, server: 127.0.0.1, port: 2080}
proxy-groups:
  - {name: select, type: select, proxies: [hk]}
rules:
  - "DOMAIN,second.example,select"
  - "MATCH,DIRECT"
dns:
  nameserver: ["https://9.9.9.9/dns-query#select"]
  fake-ip-filter-mode: rule
  fake-ip-filter: ["MATCH,fake-ip"]
`

func TestProfileFusionKeepsReferencesInTheirSources(t *testing.T) {
	document, err := mergeProfileSources(&SetupBase{Sources: []FusionSource{
		{ID: 17, YAML: fusionFirst},
		{ID: 42, YAML: fusionSecond},
	}})
	if err != nil {
		t.Fatal(err)
	}
	raw := config.DefaultRawConfig()
	if err := document.Decode(raw); err != nil {
		t.Fatal(err)
	}
	wantRules := []string{
		"SUB-RULE,(NETWORK,TCP),flclash-17-sub",
		"DOMAIN,first.example,flclash-17-select",
		"DOMAIN,second.example,flclash-42-select",
		"MATCH,flclash-17-select",
	}
	if !reflect.DeepEqual(raw.Rule, wantRules) {
		t.Fatalf("rules = %v, want %v", raw.Rule, wantRules)
	}
	if got := raw.SubRules["flclash-17-sub"][0]; got != "RULE-SET,flclash-17-site,flclash-17-select" {
		t.Fatalf("sub-rule = %s", got)
	}
	wantDNS := []string{"https://1.1.1.1/dns-query#flclash-17-select", "https://9.9.9.9/dns-query#flclash-42-select"}
	if !reflect.DeepEqual(raw.DNS.NameServer, wantDNS) {
		t.Fatalf("nameservers = %v, want %v", raw.DNS.NameServer, wantDNS)
	}
	if got := raw.DNS.FakeIPFilter; !reflect.DeepEqual(got, []string{"first.example"}) {
		t.Fatalf("merged incompatible fake-ip modes: %v", got)
	}
	if _, err := config.ParseRawConfig(raw); err != nil {
		t.Fatalf("fused config did not parse: %v", err)
	}
}

func TestProfileFusionAddsAccessAndApplicationRulesFirst(t *testing.T) {
	const appRule = "PROCESS-NAME,chat,__flclash_app_0"
	document, err := mergeProfileSources(&SetupBase{
		Sources:     []FusionSource{{ID: 17, YAML: fusionFirst}},
		AccessRules: []string{"PROCESS-NAME,bypass,DIRECT"},
		ApplicationRoutes: []FusionApplicationRoute{{
			Name: "__flclash_app_0",
			Rule: appRule,
			Sources: []FusionRouteSource{
				{ID: 17, Group: "select", Keyword: "hk"},
				{ID: 42, Group: "disabled"},
			},
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	raw := config.DefaultRawConfig()
	if err := document.Decode(raw); err != nil {
		t.Fatal(err)
	}
	if want := []string{"PROCESS-NAME,bypass,DIRECT", appRule}; !reflect.DeepEqual(raw.Rule[:2], want) {
		t.Fatalf("first rules = %v, want %v", raw.Rule[:2], want)
	}
	group := raw.ProxyGroup[len(raw.ProxyGroup)-1]
	if group["type"] != "app-route" || !reflect.DeepEqual(group["proxies"], []any{"select"}) ||
		!reflect.DeepEqual(group["node-name-contains"], map[string]any{"select": "hk"}) {
		t.Fatalf("app route group = %#v", group)
	}
	if got := raw.ProxyGroup[0]["name"]; got != "select" {
		t.Fatalf("single source renamed its original selector: %v", got)
	}
	cfg, err := config.ParseRawConfig(raw)
	if err != nil {
		t.Fatalf("fused app group did not parse: %v", err)
	}
	if got := cfg.Rules[1].Adapter(); got != "__flclash_app_0" {
		t.Fatalf("app rule routes to %q", got)
	}
}

func TestProfileFusionKeepsHealthySourcesAndPreviousConfig(t *testing.T) {
	const badSource = "proxies: [{name: broken, type: nonexistent}]"
	path := filepath.Join(t.TempDir(), "config.yaml")
	base := &SetupBase{Sources: []FusionSource{{ID: 17, YAML: badSource}, {ID: 42, YAML: fusionSecond}}}
	cfg, err := loadConfigWithBase(base, path)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Proxies["flclash-42-hk"] == nil || cfg.Proxies["flclash-17-broken"] != nil {
		t.Fatalf("fallback config proxies = %v", cfg.Proxies)
	}
	before, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	base.AccessRules = []string{"PROCESS-NAME,chat,missing"}
	if _, err := loadConfigWithBase(base, path); err == nil {
		t.Fatal("invalid fusion was applied")
	}
	after, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if string(before) != string(after) {
		t.Fatal("failed fusion overwrote the published config")
	}
}

func TestLocalHTTPProxiesParticipateInLoadBalance(t *testing.T) {
	first := localConnectProxy(t, "fatcat")
	second := localConnectProxy(t, "second")
	setup := func(base *SetupBase) *config.Config {
		t.Helper()
		document, err := mergeProfileSources(base)
		if err != nil {
			t.Fatal(err)
		}
		cfg, err := parseFusionDocument(document)
		if err != nil {
			t.Fatal(err)
		}
		return cfg
	}
	metadata := C.Metadata{NetWork: C.TCP, Host: "target.invalid", DstPort: 443}
	expectConnections := func(outbound C.Proxy, metadata C.Metadata, payloads ...string) {
		t.Helper()
		if outbound == nil {
			t.Fatal("load balancing group is missing")
		}
		for _, want := range payloads {
			ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
			conn, err := outbound.DialContext(ctx, &metadata)
			cancel()
			if err != nil {
				t.Fatal(err)
			}
			_ = conn.SetReadDeadline(time.Now().Add(2 * time.Second))
			payload, err := io.ReadAll(conn)
			_ = conn.Close()
			if err != nil || string(payload) != want {
				t.Fatalf("local proxy delivered %q, want %q (error %v)", payload, want, err)
			}
		}
	}

	t.Run("application routing uses existing groups in enabled configurations", func(t *testing.T) {
		profile := func(group string, port int) string {
			return fmt.Sprintf(`
proxies:
  - {name: local, type: http, server: 127.0.0.1, port: %d}
proxy-groups:
  - {name: %s, type: select, proxies: [local]}
`, port, group)
		}
		cfg := setup(&SetupBase{
			Sources: []FusionSource{
				{ID: 1, YAML: profile("FatCat", first)},
				{ID: 2, YAML: profile("Other", second)},
			},
			ApplicationRoutes: []FusionApplicationRoute{{
				Name: "app-local",
				Rule: "AND,((IN-TYPE,TUN),(PROCESS-NAME,downloader)),app-local",
				Sources: []FusionRouteSource{
					{ID: 1, Group: "FatCat"},
					{ID: 2, Group: "Other"},
				},
			}},
		})
		appMetadata := metadata
		appMetadata.Process = "downloader"
		if matched, _ := cfg.Rules[0].Match(&appMetadata, C.RuleMatchHelper{}); matched {
			t.Fatal("the application rule matched an HTTP ingress")
		}
		appMetadata.Type = C.TUN
		matched, name := cfg.Rules[0].Match(&appMetadata, C.RuleMatchHelper{})
		if !matched {
			t.Fatal("the application rule did not match intercepted app traffic")
		}
		expectConnections(cfg.Proxies[name], appMetadata, "fatcat", "fatcat", "fatcat")
	})

	t.Run("a mixed-port rule can select a group of local HTTP proxies", func(t *testing.T) {
		cfg := setup(&SetupBase{Sources: []FusionSource{{ID: 1, YAML: fmt.Sprintf(`
mixed-port: 7890
proxies:
  - {name: FatCat-local, type: http, server: 127.0.0.1, port: %d}
  - {name: Other-local, type: http, server: 127.0.0.1, port: %d}
proxy-groups:
  - {name: Local, type: load-balance, strategy: round-robin, proxies: [FatCat-local, Other-local]}
rules: ["MATCH,Local"]
`, first, second)}}})
		matched, name := cfg.Rules[0].Match(&metadata, C.RuleMatchHelper{})
		if !matched || name != "Local" {
			t.Fatalf("mixed ingress matched %v and selected %q", matched, name)
		}
		expectConnections(cfg.Proxies[name], metadata, "fatcat", "second", "fatcat")
	})
}

func localConnectProxy(t *testing.T, payload string) int {
	t.Helper()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodConnect || r.Host != "target.invalid:443" {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		conn, buf, err := w.(http.Hijacker).Hijack()
		if err != nil {
			t.Error(err)
			return
		}
		defer conn.Close()
		_, _ = fmt.Fprintf(buf, "HTTP/1.1 200 Connection Established\r\n\r\n%s", payload)
		_ = buf.Flush()
	}))
	t.Cleanup(server.Close)
	return server.Listener.Addr().(*net.TCPAddr).Port
}
