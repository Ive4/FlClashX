package core

import (
	"errors"
	"fmt"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/dlclark/regexp2"
	"github.com/metacubex/mihomo/config"
	"github.com/metacubex/mihomo/log"
	rulecommon "github.com/metacubex/mihomo/rules/common"
	"go.yaml.in/yaml/v3"
)

func (base *SetupBase) usesFusion() bool {
	return base != nil && (base.Sources != nil || len(base.ApplicationRoutes) != 0)
}

func loadFusedProfiles(base *SetupBase, path string) (*config.Config, error) {
	previousNames := config.GetProxyNameList()
	committed := false
	defer func() {
		if !committed {
			config.SetProxyNameList(previousNames)
		}
	}()
	document, err := mergeProfileSources(base)
	if err != nil {
		return nil, err
	}
	cfg, err := parseFusionDocument(document)
	if err != nil && len(base.Sources) > 1 {
		// The successful path parses only the final document. Validate sources
		// individually if one of them prevents the whole candidate from loading.
		if invalid := invalidFusionSources(base.Sources); len(invalid) > 0 {
			document, err = fuseProfileSources(base, invalid)
			if err == nil {
				cfg, err = parseFusionDocument(document)
			}
		}
	}
	if err != nil {
		return nil, err
	}
	if err := writeConfigDocument(path, document); err != nil {
		closeFusionProviders(cfg)
		return nil, err
	}
	committed = true
	return withPlatformLimits(cfg), nil
}

func parseFusionDocument(document *yaml.Node) (*config.Config, error) {
	raw := config.DefaultRawConfig()
	if err := document.Decode(raw); err != nil {
		return nil, err
	}
	return config.ParseRawConfig(raw)
}

func closeFusionProviders(cfg *config.Config) {
	for _, item := range cfg.Providers {
		if closer, ok := item.(interface{ Close() error }); ok {
			_ = closer.Close()
		}
	}
	for _, item := range cfg.RuleProviders {
		if closer, ok := item.(interface{ Close() error }); ok {
			_ = closer.Close()
		}
	}
}

func invalidFusionSources(sources []FusionSource) map[int64]error {
	invalid := make(map[int64]error)
	for _, source := range sources {
		root, err := readFusionSource(source)
		if err == nil {
			var cfg *config.Config
			cfg, err = parseFusionDocument(root)
			if err == nil {
				closeFusionProviders(cfg)
			}
		}
		if err != nil {
			invalid[source.ID] = err
		}
	}
	return invalid
}

func mergeProfileSources(base *SetupBase) (*yaml.Node, error) {
	return fuseProfileSources(base, nil)
}

func fuseProfileSources(base *SetupBase, invalid map[int64]error) (*yaml.Node, error) {
	root := fusionMap()
	sources := make(map[int64]fusionNames, len(base.Sources))
	rules := slices.Clone(base.AccessRules)
	var failures []error
	var ordinary []string
	var fallback string
	seen := make(map[int64]bool, len(base.Sources))
	for _, source := range base.Sources {
		if seen[source.ID] {
			return nil, fmt.Errorf("duplicate fusion source %d", source.ID)
		}
		seen[source.ID] = true
		err := invalid[source.ID]
		var input *yaml.Node
		var names fusionNames
		if err == nil {
			input, err = readFusionSource(source)
		}
		if err == nil {
			names, err = scopeFusionSource(input, source.ID, len(base.Sources) > 1)
		}
		if err != nil {
			failure := fmt.Errorf("profile %d: %w", source.ID, err)
			log.Warnln("config fusion skipped %v", failure)
			failures = append(failures, failure)
			continue
		}
		sources[source.ID] = names
		for _, rule := range fusionStrings(fusionGet(input, "rules")) {
			if len(base.Sources) > 1 && isMatchRule(rule) {
				if fallback == "" {
					fallback = rule
				}
				break
			}
			ordinary = append(ordinary, rule)
		}
		mergeFusionSource(root, input)
	}
	if len(base.Sources) > 0 && len(sources) == 0 {
		return nil, errors.Join(failures...)
	}
	if len(base.Sources) == 0 && base.Overlay != "" {
		var err error
		root, err = readFusionSource(FusionSource{YAML: base.Overlay})
		if err != nil {
			return nil, err
		}
		ordinary = fusionStrings(fusionGet(root, "rules"))
	}
	used := make(map[string]bool)
	for _, names := range sources {
		for _, name := range names.outbounds {
			used[name] = true
		}
		for _, name := range names.providers {
			used[name] = true
		}
	}
	for _, route := range base.ApplicationRoutes {
		name := route.Name
		if name == "" {
			return nil, errors.New("application route name is empty")
		}
		for used[name] {
			name += "_"
		}
		used[name] = true
		proxies := make([]string, 0, len(route.Sources))
		keywords := make(map[string]string)
		routeSources := make(map[int64]bool)
		for _, source := range route.Sources {
			group := sources[source.ID].groups[source.Group]
			if group == "" || routeSources[source.ID] {
				continue
			}
			routeSources[source.ID] = true
			proxies = append(proxies, group)
			if keyword := strings.TrimSpace(source.Keyword); keyword != "" {
				keywords[group] = keyword
			}
		}
		if len(proxies) == 0 {
			proxies = []string{"REJECT"}
		}
		group := fusionMap()
		setMappingValue(group, "name", fusionString(name))
		setMappingValue(group, "type", fusionString("app-route"))
		setMappingValue(group, "empty-fallback", fusionString("REJECT"))
		setMappingValue(group, "hidden", &yaml.Node{Kind: yaml.ScalarNode, Tag: "!!bool", Value: "true"})
		setMappingValue(group, "proxies", fusionSequence(proxies))
		if base.TestURL != "" {
			setMappingValue(group, "url", fusionString(base.TestURL))
		}
		if len(keywords) > 0 {
			mapping := fusionMap()
			for _, proxy := range proxies {
				if keyword := keywords[proxy]; keyword != "" {
					setMappingValue(mapping, proxy, fusionString(keyword))
				}
			}
			setMappingValue(group, "node-name-contains", mapping)
		}
		appendFusionItems(root, "proxy-groups", group)
		rules = append(rules, rewriteFusionRule(route.Rule, fusionNames{outbounds: map[string]string{route.Name: name}}))
	}
	if len(base.ApplicationRoutes) > 0 {
		mode := fusionValue(fusionGet(root, "find-process-mode"))
		if mode == "off" {
			setMappingValue(root, "find-process-mode", fusionString("strict"))
		}
	}
	rules = append(rules, ordinary...)
	if fallback != "" {
		rules = append(rules, fallback)
	}
	setMappingValue(root, "rules", fusionSequence(rules))
	return &yaml.Node{Kind: yaml.DocumentNode, Content: []*yaml.Node{root}}, nil
}

func readFusionSource(source FusionSource) (*yaml.Node, error) {
	var document *yaml.Node
	if source.Path != "" {
		var err error
		document, err = mergeProfileBase(&SetupBase{Path: source.Path, Overlay: source.YAML})
		if err != nil {
			return nil, err
		}
	} else {
		document = &yaml.Node{}
		if err := yaml.Unmarshal([]byte(source.YAML), document); err != nil {
			return nil, err
		}
		retagShortIDs(document)
	}
	root, err := documentMapping(document)
	if err != nil {
		return nil, err
	}
	root, err = flattenFusionNode(root, make(map[*yaml.Node]bool))
	if err != nil {
		return nil, err
	}
	for _, key := range []string{"proxy-providers", "rule-providers", "sub-rules", "dns", "sniffer", "tun"} {
		if section := fusionGet(root, key); section != nil && section.Kind != yaml.MappingNode {
			return nil, fmt.Errorf("%s must be a mapping", key)
		}
	}
	for _, key := range []string{"proxies", "proxy-groups", "rules"} {
		if section := fusionGet(root, key); section != nil && section.Kind != yaml.SequenceNode {
			return nil, fmt.Errorf("%s must be a list", key)
		}
	}
	return root, nil
}

func flattenFusionNode(node *yaml.Node, parents map[*yaml.Node]bool) (*yaml.Node, error) {
	node = resolveAlias(node)
	if parents[node] {
		return nil, errors.New("recursive YAML alias in config")
	}
	parents[node] = true
	defer delete(parents, node)
	copy := *node
	copy.Anchor = ""
	copy.Content = nil
	if node.Kind != yaml.MappingNode {
		for _, item := range node.Content {
			child, err := flattenFusionNode(item, parents)
			if err != nil {
				return nil, err
			}
			copy.Content = append(copy.Content, child)
		}
		return &copy, nil
	}
	seen := make(map[string]bool)
	var merges []*yaml.Node
	for i := 0; i < len(node.Content); i += 2 {
		key := node.Content[i]
		value, err := flattenFusionNode(node.Content[i+1], parents)
		if err != nil {
			return nil, err
		}
		if key.ShortTag() == "!!merge" {
			merges = append(merges, value)
			continue
		}
		if key.Kind != yaml.ScalarNode || seen[key.Value] {
			return nil, fmt.Errorf("invalid or duplicate config key %q", key.Value)
		}
		seen[key.Value] = true
		copy.Content = append(copy.Content, key, value)
	}
	for _, merge := range merges {
		mappings := []*yaml.Node{merge}
		if merge.Kind == yaml.SequenceNode {
			mappings = merge.Content
		}
		for _, mapping := range mappings {
			if mapping.Kind != yaml.MappingNode {
				return nil, errors.New("YAML merge must use a mapping")
			}
			for i := 0; i < len(mapping.Content); i += 2 {
				key := mapping.Content[i]
				if !seen[key.Value] {
					seen[key.Value] = true
					copy.Content = append(copy.Content, key, mapping.Content[i+1])
				}
			}
		}
	}
	return &copy, nil
}

type fusionNames struct {
	outbounds     map[string]string
	groups        map[string]string
	providers     map[string]string
	ruleProviders map[string]string
	subRules      map[string]string
}

func scopeFusionSource(root *yaml.Node, id int64, qualify bool) (fusionNames, error) {
	names := fusionNames{
		outbounds: make(map[string]string), groups: make(map[string]string), providers: make(map[string]string),
		ruleProviders: make(map[string]string), subRules: make(map[string]string),
	}
	prefix := ""
	if qualify {
		prefix = "flclash-" + strconv.FormatInt(id, 10) + "-"
	}
	var staticProxies, groups, providers []string
	for _, proxy := range fusionItems(fusionGet(root, "proxies")) {
		name := fusionValue(fusionGet(proxy, "name"))
		if name == "" || names.outbounds[name] != "" {
			return names, fmt.Errorf("invalid or duplicate proxy name %q", name)
		}
		names.outbounds[name] = prefix + name
		staticProxies = append(staticProxies, name)
	}
	for _, group := range fusionItems(fusionGet(root, "proxy-groups")) {
		name := fusionValue(fusionGet(group, "name"))
		if name == "" || names.outbounds[name] != "" {
			return names, fmt.Errorf("invalid or duplicate proxy group %q", name)
		}
		names.outbounds[name] = prefix + name
		names.groups[name] = prefix + name
		groups = append(groups, name)
	}
	for key, aliases := range map[string]map[string]string{
		"proxy-providers": names.providers, "rule-providers": names.ruleProviders, "sub-rules": names.subRules,
	} {
		if section := fusionGet(root, key); section != nil {
			for i := 0; i < len(section.Content); i += 2 {
				name := section.Content[i].Value
				aliases[name] = prefix + name
				if key == "proxy-providers" {
					providers = append(providers, name)
				}
			}
		}
	}
	if !qualify {
		return names, nil
	}
	global := names.outbounds["GLOBAL"] == ""
	if global {
		names.outbounds["GLOBAL"] = prefix + "GLOBAL"
	}
	for _, proxy := range fusionItems(fusionGet(root, "proxies")) {
		rewriteFusionFields(proxy, names.outbounds, "name", "dialer-proxy")
		rewriteFusionServers(proxy, names.outbounds, "dns")
	}
	slices.Sort(staticProxies)
	slices.Sort(providers)
	for _, group := range fusionItems(fusionGet(root, "proxy-groups")) {
		if err := scopeFusionGroup(group, names, staticProxies, providers, prefix); err != nil {
			return names, err
		}
	}
	rewriteFusionProviders(root, names, prefix)
	rewriteFusionRuleLists(root, names)
	rewriteFusionDNS(fusionGet(root, "dns"), names)
	rewriteFusionFields(fusionGet(root, "ntp"), names.outbounds, "dialer-proxy")
	for _, section := range []string{"listeners", "tunnels"} {
		for _, item := range fusionItems(fusionGet(root, section)) {
			rewriteFusionFields(item, names.outbounds, "proxy")
		}
	}
	for key, fields := range map[string][]string{
		"tun":     {"route-address-set", "route-exclude-address-set"},
		"sniffer": {"force-domain", "skip-domain", "skip-src-address", "skip-dst-address"},
	} {
		rewriteFusionRuleSets(fusionGet(root, key), names.ruleProviders, fields...)
	}
	if global && fusionHasReference(root, names.outbounds["GLOBAL"]) {
		group := fusionMap()
		setMappingValue(group, "name", fusionString(names.outbounds["GLOBAL"]))
		setMappingValue(group, "type", fusionString("select"))
		setMappingValue(group, "proxies", fusionSequence(append([]string{"DIRECT", "REJECT"}, qualifyNames(append(staticProxies, groups...), names.outbounds)...)))
		appendFusionItems(root, "proxy-groups", group)
	}
	return names, nil
}

func scopeFusionGroup(group *yaml.Node, names fusionNames, staticProxies, providers []string, prefix string) error {
	all := fusionValue(fusionGet(group, "include-all")) == "true"
	includeProxies := all || fusionValue(fusionGet(group, "include-all-proxies")) == "true"
	use := fusionStrings(fusionGet(group, "use"))
	if all || fusionValue(fusionGet(group, "include-all-providers")) == "true" {
		use = providers
		fusionDelete(group, "use")
	}
	proxies := fusionStrings(fusionGet(group, "proxies"))
	if includeProxies {
		filter := fusionValue(fusionGet(group, "filter"))
		if filter == "" {
			proxies = append(proxies, staticProxies...)
		} else {
			var filters []*regexp2.Regexp
			for _, expression := range strings.Split(filter, "`") {
				reg, err := regexp2.Compile(expression, regexp2.None)
				if err != nil {
					return err
				}
				filters = append(filters, reg)
			}
			for _, proxy := range staticProxies {
				for _, reg := range filters {
					if match, _ := reg.MatchString(proxy); match {
						proxies = append(proxies, proxy)
					}
				}
			}
		}
		if len(proxies) == 0 && len(use) == 0 {
			fallback := fusionValue(fusionGet(group, "empty-fallback"))
			if fallback == "" {
				fallback = "COMPATIBLE"
			}
			proxies = []string{fallback}
		}
	}
	for _, key := range []string{"include-all", "include-all-proxies", "include-all-providers"} {
		fusionDelete(group, key)
	}
	if len(proxies) > 0 {
		setMappingValue(group, "proxies", fusionSequence(qualifyNames(proxies, names.outbounds)))
	}
	if len(use) > 0 {
		setMappingValue(group, "use", fusionSequence(qualifyNames(use, names.providers)))
	}
	setMappingValue(group, "source-name-prefix", fusionString(prefix))
	rewriteFusionFields(group, names.outbounds, "name", "empty-fallback", "default-selected")
	rewriteFusionKeys(fusionGet(group, "use-position"), names.providers)
	return nil
}

func rewriteFusionProviders(root *yaml.Node, names fusionNames, prefix string) {
	for key, aliases := range map[string]map[string]string{"proxy-providers": names.providers, "rule-providers": names.ruleProviders} {
		mapping := fusionGet(root, key)
		if mapping == nil {
			continue
		}
		for i := 0; i < len(mapping.Content); i += 2 {
			name, spec := mapping.Content[i].Value, mapping.Content[i+1]
			mapping.Content[i] = fusionString(aliases[name])
			rewriteFusionFields(spec, names.outbounds, "proxy", "dialer-proxy")
			if key == "proxy-providers" {
				override := fusionGet(spec, "override")
				if override == nil {
					override = fusionMap()
					setMappingValue(spec, "override", override)
				}
				additional := fusionValue(fusionGet(override, "additional-prefix"))
				setMappingValue(override, "additional-prefix", fusionString(prefix+additional))
				rewriteFusionFields(override, names.outbounds, "dialer-proxy")
				for _, proxy := range fusionItems(fusionGet(spec, "payload")) {
					rewriteFusionFields(proxy, names.outbounds, "dialer-proxy")
					rewriteFusionServers(proxy, names.outbounds, "dns")
				}
			}
		}
	}
}

func rewriteFusionRuleLists(root *yaml.Node, names fusionNames) {
	rewrite := func(node *yaml.Node) {
		for i, rule := range fusionItems(node) {
			node.Content[i] = fusionString(rewriteFusionRule(rule.Value, names))
		}
	}
	rewrite(fusionGet(root, "rules"))
	if subRules := fusionGet(root, "sub-rules"); subRules != nil {
		rewriteFusionKeys(subRules, names.subRules)
		for i := 1; i < len(subRules.Content); i += 2 {
			rewrite(subRules.Content[i])
		}
	}
}

var nestedFusionRuleSet = regexp.MustCompile(`(?i)(\(\s*RULE-SET\s*,\s*)([^,()]+?)(\s*[,\)])`)

func rewriteFusionRule(rule string, names fusionNames) string {
	kind, payload, target, params := rulecommon.ParseRulePayload(rule, true)
	if target == "" {
		return rule
	}
	targets := names.outbounds
	switch kind {
	case "SUB-RULE":
		targets = names.subRules
		fallthrough
	case "AND", "OR", "NOT":
		payload = nestedFusionRuleSet.ReplaceAllStringFunc(payload, func(match string) string {
			parts := nestedFusionRuleSet.FindStringSubmatch(match)
			return parts[1] + fusionName(parts[2], names.ruleProviders) + parts[3]
		})
	case "RULE-SET":
		payload = fusionName(payload, names.ruleProviders)
	}
	target = fusionName(target, targets)
	if kind == "MATCH" {
		return kind + "," + target
	}
	return strings.Join(append([]string{kind, payload, target}, params...), ",")
}

var fusionDNSServers = []string{"nameserver", "default-nameserver", "fallback", "proxy-server-nameserver", "direct-nameserver"}

func rewriteFusionDNS(dns *yaml.Node, names fusionNames) {
	rewriteFusionServers(dns, names.outbounds, fusionDNSServers...)
	for _, key := range []string{"nameserver-policy", "proxy-server-nameserver-policy"} {
		if policy := fusionGet(dns, key); policy != nil {
			for i := 0; i < len(policy.Content); i += 2 {
				entry := policy.Content[i].Value
				if strings.HasPrefix(strings.ToLower(entry), "rule-set:") && !strings.Contains(entry, ",") {
					policy.Content[i] = fusionString(entry[:9] + fusionName(entry[9:], names.ruleProviders))
				} else {
					policy.Content[i] = fusionString(fusionRuleSetRefs(entry, names.ruleProviders))
				}
				policy.Content[i+1] = rewriteFusionServerNode(policy.Content[i+1], names.outbounds)
			}
		}
	}
	if fusionValue(fusionGet(dns, "fake-ip-filter-mode")) == "rule" {
		for i, rule := range fusionItems(fusionGet(dns, "fake-ip-filter")) {
			fusionGet(dns, "fake-ip-filter").Content[i] = fusionString(rewriteFusionRule(rule.Value, fusionNames{ruleProviders: names.ruleProviders}))
		}
	} else {
		rewriteFusionRuleSets(dns, names.ruleProviders, "fake-ip-filter")
	}
	rewriteFusionRuleSets(fusionGet(dns, "fallback-filter"), names.ruleProviders, "domain", "ipcidr")
}

func rewriteFusionRuleSets(mapping *yaml.Node, names map[string]string, fields ...string) {
	for _, field := range fields {
		node := fusionGet(mapping, field)
		for i, item := range fusionItems(node) {
			node.Content[i] = fusionString(fusionRuleSetRefs(item.Value, names))
		}
	}
}

func fusionRuleSetRefs(value string, names map[string]string) string {
	if !strings.HasPrefix(strings.ToLower(value), "rule-set:") {
		return value
	}
	target, suffix, found := strings.Cut(value[9:], ":")
	result := value[:9] + strings.Join(qualifyNames(strings.Split(target, ","), names), ",")
	if found {
		result += ":" + suffix
	}
	return result
}

func rewriteFusionServers(mapping *yaml.Node, names map[string]string, fields ...string) {
	for _, field := range fields {
		if node := fusionGet(mapping, field); node != nil {
			setMappingValue(mapping, field, rewriteFusionServerNode(node, names))
		}
	}
}

func rewriteFusionServerNode(node *yaml.Node, names map[string]string) *yaml.Node {
	if node.Kind == yaml.ScalarNode {
		return fusionString(rewriteFusionServer(node.Value, names))
	}
	for i, item := range fusionItems(node) {
		node.Content[i] = fusionString(rewriteFusionServer(item.Value, names))
	}
	return node
}

func rewriteFusionServer(server string, names map[string]string) string {
	head, fragment, hasFragment := strings.Cut(server, "#")
	if scheme, tail, found := strings.Cut(head, "://"); found {
		switch strings.ToLower(scheme) {
		case "ts", "tailscale", "et", "easytier":
			end := strings.IndexAny(tail, "/?")
			if end < 0 {
				end = len(tail)
			}
			if name, err := url.PathUnescape(tail[:end]); err == nil && names[name] != "" {
				head = scheme + "://" + names[name] + tail[end:]
			}
		}
	}
	if !hasFragment {
		return head
	}
	parts := strings.Split(fragment, "&")
	for i, part := range parts {
		if name, err := url.PathUnescape(part); err == nil && !strings.Contains(name, "=") && names[name] != "" {
			parts[i] = (&url.URL{Fragment: names[name]}).EscapedFragment()
		}
	}
	return head + "#" + strings.Join(parts, "&")
}

func mergeFusionSource(dest, source *yaml.Node) {
	for i := 0; i < len(source.Content); i += 2 {
		key, value := source.Content[i].Value, source.Content[i+1]
		if isNull(value) {
			continue
		}
		switch key {
		case "rules":
			continue
		case "proxies", "proxy-groups":
			appendFusionItems(dest, key, fusionItems(value)...)
		case "proxy-providers", "rule-providers", "sub-rules", "hosts":
			if current := fusionGet(dest, key); current != nil {
				mergeFusionMap(current, value, false)
			} else {
				setMappingValue(dest, key, value)
			}
		case "dns":
			if current := fusionGet(dest, key); current != nil {
				mergeFusionDNS(current, value)
			} else {
				setMappingValue(dest, key, value)
			}
		default:
			if fusionGet(dest, key) == nil {
				setMappingValue(dest, key, value)
			}
		}
	}
}

func mergeFusionDNS(dest, source *yaml.Node) {
	mode := fusionValue(fusionGet(dest, "fake-ip-filter-mode"))
	if mode == "" && fusionGet(dest, "fake-ip-filter") == nil {
		mode = fusionValue(fusionGet(source, "fake-ip-filter-mode"))
	}
	sourceMode := fusionValue(fusionGet(source, "fake-ip-filter-mode"))
	if mode == "" && sourceMode != "" && sourceMode != "blacklist" {
		setMappingValue(dest, "fake-ip-filter-mode", fusionString("blacklist"))
	}
	for i := 0; i < len(source.Content); i += 2 {
		key, value := source.Content[i].Value, source.Content[i+1]
		if isNull(value) {
			continue
		}
		if key == "fake-ip-filter" && defaultFusionFilterMode(mode) != defaultFusionFilterMode(sourceMode) {
			continue
		}
		current := fusionGet(dest, key)
		switch {
		case current == nil:
			setMappingValue(dest, key, value)
		case value.Kind == yaml.MappingNode && current.Kind == yaml.MappingNode:
			mergeFusionMap(current, value, key == "fallback-filter")
		case value.Kind == yaml.SequenceNode && current.Kind == yaml.SequenceNode &&
			(slices.Contains(fusionDNSServers, key) || key == "fake-ip-filter"):
			setMappingValue(dest, key, unionFusionStrings(current, value))
		}
	}
}

func defaultFusionFilterMode(mode string) string {
	if mode == "" {
		return "blacklist"
	}
	return mode
}

func mergeFusionMap(dest, source *yaml.Node, mergeLists bool) {
	for i := 0; i < len(source.Content); i += 2 {
		key, value := source.Content[i].Value, source.Content[i+1]
		if isNull(value) {
			continue
		}
		if current := fusionGet(dest, key); current == nil {
			setMappingValue(dest, key, value)
		} else if mergeLists && current.Kind == yaml.SequenceNode && value.Kind == yaml.SequenceNode {
			setMappingValue(dest, key, unionFusionStrings(current, value))
		}
	}
}

func unionFusionStrings(first, second *yaml.Node) *yaml.Node {
	var entries []string
	seen := make(map[string]bool)
	for _, values := range []*yaml.Node{first, second} {
		for _, item := range fusionItems(values) {
			if !seen[item.Value] {
				seen[item.Value] = true
				entries = append(entries, item.Value)
			}
		}
	}
	return fusionSequence(entries)
}

func fusionMap() *yaml.Node {
	return &yaml.Node{Kind: yaml.MappingNode, Tag: "!!map"}
}

func fusionString(value string) *yaml.Node {
	return &yaml.Node{Kind: yaml.ScalarNode, Tag: "!!str", Value: value}
}

func fusionSequence(values []string) *yaml.Node {
	result := &yaml.Node{Kind: yaml.SequenceNode, Tag: "!!seq"}
	for _, value := range values {
		result.Content = append(result.Content, fusionString(value))
	}
	return result
}

func appendFusionItems(mapping *yaml.Node, key string, items ...*yaml.Node) {
	if len(items) == 0 {
		return
	}
	node := fusionGet(mapping, key)
	if node == nil {
		node = fusionSequence(nil)
		setMappingValue(mapping, key, node)
	}
	node.Content = append(node.Content, items...)
}

func fusionGet(mapping *yaml.Node, key string) *yaml.Node {
	if mapping != nil && mapping.Kind == yaml.MappingNode {
		for i := 0; i < len(mapping.Content); i += 2 {
			if item := mapping.Content[i+1]; mapping.Content[i].Value == key && !isNull(item) {
				return item
			}
		}
	}
	return nil
}

func fusionDelete(mapping *yaml.Node, key string) {
	for i := 0; i < len(mapping.Content); i += 2 {
		if mapping.Content[i].Value == key {
			mapping.Content = slices.Delete(mapping.Content, i, i+2)
			return
		}
	}
}

func fusionItems(node *yaml.Node) []*yaml.Node {
	if node != nil && node.Kind == yaml.SequenceNode {
		return node.Content
	}
	return nil
}

func fusionValue(node *yaml.Node) string {
	if node != nil && node.Kind == yaml.ScalarNode {
		return node.Value
	}
	return ""
}

func fusionStrings(node *yaml.Node) []string {
	var values []string
	for _, item := range fusionItems(node) {
		values = append(values, item.Value)
	}
	return values
}

func fusionName(name string, names map[string]string) string {
	if qualified := names[name]; qualified != "" {
		return qualified
	}
	return name
}

func qualifyNames(values []string, names map[string]string) []string {
	result := make([]string, 0, len(values))
	for _, value := range values {
		result = append(result, fusionName(value, names))
	}
	return result
}

func rewriteFusionFields(mapping *yaml.Node, names map[string]string, fields ...string) {
	for _, field := range fields {
		if value := fusionValue(fusionGet(mapping, field)); names[value] != "" {
			setMappingValue(mapping, field, fusionString(names[value]))
		}
	}
}

func rewriteFusionKeys(mapping *yaml.Node, names map[string]string) {
	if mapping == nil {
		return
	}
	for i := 0; i < len(mapping.Content); i += 2 {
		key := mapping.Content[i].Value
		mapping.Content[i] = fusionString(fusionName(key, names))
	}
}

func fusionHasReference(node *yaml.Node, reference string) bool {
	if node.Kind == yaml.ScalarNode && strings.Contains(node.Value, reference) {
		return true
	}
	for _, item := range node.Content {
		if fusionHasReference(item, reference) {
			return true
		}
	}
	return false
}
