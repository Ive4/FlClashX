import { useLayoutEffect, useState } from 'react';
import { BrowserRouter, Navigate, Route, Routes, useLocation, useSearchParams } from 'react-router';

import { AppShell } from './AppShell';
import { AccessList, ApplicationProxy, ApplicationRules, type AccessView } from './ApplicationProxy';
import { BackupHome, BackupProvider, type BackupBindings } from './Backup';
import { isPrimaryDestination } from '../shell/PrimaryNavigation';
import { ConnectionDetails, Dashboard, baseSections, type ModeLabel } from './Dashboard';
import { Diagnostics } from './Diagnostics';
import { ProfileDetails, ProfileExtension, ProfileImport, Profiles } from './Profiles';
import { Proxies } from './Proxies';
import { ResourcePage, ResourcesHome } from './Resources';
import {
  About, AdvancedSettings, AppearancePage, DisclaimerPage, GeneralSettings, Language,
  Settings, SettingsFormPage, Shortcuts, ThemePreview, appearanceDefaults, type Appearance, type SettingsValues,
} from './Settings';
import { hasPackages, hasProcessRules, initialProfiles, initialRules, samplePlatform, type Profile } from './sample-data';
import { settingsBack, type FieldValues } from './view';

function applyAppearance(value: Appearance) {
  const root = document.documentElement;
  if (value.theme === '跟随系统') delete root.dataset.theme;
  else root.dataset.theme = value.theme === '深色' ? 'dark' : 'light';
  root.style.fontSize = value.scale;
  root.toggleAttribute('data-ui-solid', !value.glass || value.reduceTransparency);
  root.toggleAttribute('data-ui-still', !value.animation || value.reduceMotion);
  root.toggleAttribute('data-ui-pure-black', value.pureBlack);
  root.toggleAttribute('data-ui-mono', value.font === '等宽字体');
  if (value.color === '松石绿') root.dataset.uiAccent = 'green';
  else if (value.color === '紫罗兰') root.dataset.uiAccent = 'violet';
  else delete root.dataset.uiAccent;
}

function ConnectionRoute({ connected, mode }: { connected: boolean; mode: ModeLabel }) {
  const [params] = useSearchParams();
  return <ConnectionDetails connected={connected} mode={mode} back={params.get('from') === 'settings' ? settingsBack : undefined} />;
}

function HarmonyRoutes() {
  const location = useLocation();
  const [platform] = useState(() => samplePlatform(location.search));
  const [scenario] = useState(() => new URLSearchParams(location.search).get('scenario'));
  const [profiles, setProfiles] = useState(scenario === 'empty' ? [] : initialProfiles);
  const [draft, setDraft] = useState(scenario === 'empty' ? [] : ['daily', 'work']);
  const [applied, setApplied] = useState(scenario === 'empty' ? []
    : scenario === 'pending' || scenario === 'apply-error' ? ['daily'] : ['daily', 'work']);
  const [rules, setRules] = useState(scenario === 'empty' ? [] : initialRules);
  const [connected, setConnected] = useState(scenario !== 'empty' && scenario !== 'disconnected');
  const [mode, setMode] = useState<ModeLabel>('规则');
  const [selected, setSelected] = useState<Record<string, string>>({});
  const [access, setAccess] = useState<AccessView>({
    mode: '允许名单', apps: ['wecom', 'telegram'], lookup: true, match: '进程名称',
  });
  const [appearance, setAppearance] = useState(appearanceDefaults);
  const [language, setLanguage] = useState('简体中文');
  const [developer, setDeveloper] = useState(false);
  const [sections, setSections] = useState(baseSections);
  const [settingsValues, setSettingsValues] = useState<SettingsValues>({});
  const [bindings, setBindings] = useState<BackupBindings>({ webdav: false, github: false, gitee: false });
  const [profileSequence, setProfileSequence] = useState(1);
  const logging = settingsValues.logging?.capture === true;
  const editableRules = hasPackages(platform) || hasProcessRules(platform);
  const pushedFromHome = new URLSearchParams(location.search).get('from') === 'home';
  const navigation = (isPrimaryDestination(location.pathname) && !pushedFromHome)
    || location.pathname === '/settings/appearance/preview';

  useLayoutEffect(() => {
    applyAppearance(appearance);
  }, [appearance]);

  function saveSettings(page: string, next: FieldValues) {
    setSettingsValues((values) => ({ ...values, [page]: next }));
  }

  function addProfile(profile: Omit<Profile, 'id'>) {
    setProfiles([...profiles, { ...profile, id: `example-${profileSequence}` }]);
    setProfileSequence(profileSequence + 1);
  }

  function removeProfile(profile: Profile) {
    setProfiles(profiles.filter(({ id }) => id !== profile.id));
    setDraft(draft.filter((id) => id !== profile.id));
    setApplied(applied.filter((id) => id !== profile.id));
  }

  return (
    <AppShell navigation={navigation}>
      <Routes>
        <Route index element={<Navigate to={scenario === 'first-launch' ? '/welcome' : '/home'} replace />} />
        <Route path="/welcome" element={<DisclaimerPage firstLaunch />} />
        <Route path="/home" element={<Dashboard platform={platform} connected={connected} setConnected={setConnected}
          mode={mode} setMode={setMode} profiles={profiles} applied={applied} selected={selected} rules={editableRules ? rules : []}
          sections={sections} setSections={setSections} />} />
        <Route path="/home/connection" element={<ConnectionRoute connected={connected} mode={mode} />} />
        <Route path="/nodes" element={<Proxies profiles={profiles} applied={applied} selected={selected}
          onSelect={(group, node) => setSelected({ ...selected, [group]: node })} />} />
        <Route path="/profiles" element={<Profiles platform={platform} profiles={profiles} draft={draft} applied={applied}
          setDraft={setDraft} onApply={() => setApplied([...draft])} onRemove={removeProfile} onSort={setProfiles} add={addProfile}
          showApplyError={scenario === 'apply-error'} />} />
        <Route path="/profiles/import" element={<ProfileImport platform={platform} add={addProfile} />} />
        <Route path="/profiles/:id" element={<ProfileDetails profiles={profiles}
          replace={(profile) => setProfiles(profiles.map((item) => item.id === profile.id ? profile : item))} />} />
        <Route path="/profiles/:id/extend" element={<ProfileExtension profiles={profiles} platform={platform} />} />
        <Route path="/profiles/:id/extend/:kind" element={<ResourcePage platform={platform} />} />
        <Route path="/settings" element={<Settings platform={platform} ruleCount={editableRules ? rules.length : 0}
          theme={appearance.theme} developer={developer} language={language} changeLanguage={setLanguage} logging={logging} />} />
        <Route path="/settings/language" element={<Language language={language} change={setLanguage} />} />
        <Route path="/settings/appearance" element={<AppearancePage value={appearance} change={setAppearance} />} />
        <Route path="/settings/appearance/preview" element={<ThemePreview />} />
        <Route path="/settings/backup" element={<BackupHome bindings={bindings} />} />
        <Route path="/settings/backup/:provider" element={<BackupProvider bindings={bindings}
          setBinding={(provider, state) => setBindings({ ...bindings, [provider]: state })} />} />
        <Route path="/settings/applications" element={<ApplicationProxy platform={platform} rules={rules} access={access} />} />
        <Route path="/settings/access-list" element={<AccessList platform={platform} saved={access} save={setAccess} />} />
        <Route path="/settings/application-rules" element={<ApplicationRules platform={platform} rules={rules} profiles={profiles}
          enabled={draft} applied={applied} update={setRules} />} />
        <Route path="/settings/records/:feed/:id?" element={<Diagnostics connected={connected} logging={logging} />} />
        <Route path="/settings/advanced" element={<AdvancedSettings />} />
        <Route path="/settings/general" element={<GeneralSettings platform={platform} values={settingsValues} onSave={saveSettings} />} />
        <Route path="/settings/resources" element={<ResourcesHome />} />
        <Route path="/settings/resources/:kind" element={<ResourcePage platform={platform} />} />
        <Route path="/settings/custom-resources" element={<ResourcesHome custom />} />
        <Route path="/settings/shortcuts" element={<Shortcuts />} />
        <Route path="/settings/disclaimer" element={<DisclaimerPage />} />
        <Route path="/settings/about" element={<About developer={developer} changeDeveloper={setDeveloper} />} />
        <Route path="/settings/:page" element={<SettingsFormPage platform={platform} values={settingsValues}
          onSave={saveSettings} />} />
        <Route path="*" element={<Navigate to="/home" replace />} />
      </Routes>
    </AppShell>
  );
}

export function HarmonyApp() {
  return <BrowserRouter><HarmonyRoutes /></BrowserRouter>;
}
