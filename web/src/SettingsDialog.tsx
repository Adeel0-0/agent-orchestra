import { useEffect, useRef, type ReactNode, type RefObject } from "react";
import { ACCESS_LEVELS, accessName, accessText } from "./access";
import { AgentTable } from "./AgentTable";
import { AGENTS, agentName } from "./agents";
import { shortcut } from "./composer";
import { Dialog } from "./Dialog";
import { chooseLook, useNewLook } from "./look";
import { NOTIFY_ABOUT } from "./notify";
import { startsHere } from "./startsHere";
import type { Health, Settings, Theme } from "./types";

type Props = {
  error: string;
  close: () => void;
  theme: Theme;
  setTheme: (theme: Theme) => void;
  notify: boolean;
  setNotify: (on: boolean) => void;
  settings: Settings;
  /** Keeps a default on the server. */
  save: (change: Partial<Settings>) => void;
  health: readonly Health[];
  checking: boolean;
  check: () => void;
};

/** One dialog for both looks: it stays open when the look changes in it, and the focus stays
 * on that setting. */
export function SettingsDialog(props: Props) {
  const isNew = useNewLook(),
    look = useRef<HTMLInputElement>(null),
    drawn = useRef(isNew);
  useEffect(() => {
    if (drawn.current !== isNew) look.current?.focus();
    drawn.current = isNew;
  }, [isNew]);
  const Page = isNew ? NewSettings : OldSettings;
  return (
    <Dialog
      title="Settings"
      error={props.error}
      label="Close settings"
      close={props.close}
    >
      <Page {...props} look={look} />
    </Dialog>
  );
}
type PageProps = Props & { look: RefObject<HTMLInputElement | null> };

const THEMES: [Theme, string][] = [
  ["system", "Same as system"],
  ["light", "Light"],
  ["dark", "Dark"],
];
/** What the keys do, in the order one needs them. */
const KEYS: [does: string, keys: string][] = [
  ["New session", shortcut("N")],
  ["Search", shortcut("K")],
  ["Open folder", shortcut("O")],
  ["Settings", shortcut(",")],
  ["Next thing that needs you", "F8"],
  ["Back to where you were", "Alt+←"],
  ["Allow a single action", "A"],
  ["Deny the open request", "D"],
  ["Choose the agent", shortcut("Shift+P")],
  ["New line in a message", "Shift+Enter"],
  ["Earlier message, in an empty box", "↑"],
  ["Close what is open, or stop the agent", "Esc"],
];

/** A name on the left, its control on the right, and under both what it means. */
const Line = ({
  name,
  about,
  children,
}: {
  name: ReactNode;
  about?: ReactNode;
  children: ReactNode;
}) => (
  <div className="line">
    <span className="line-name">{name}</span>
    <span className="line-control">{children}</span>
    {about && <small>{about}</small>}
  </div>
);

function Check({
  name,
  about,
  on,
  set,
  box,
}: {
  name: string;
  about: string;
  on: boolean;
  box?: RefObject<HTMLInputElement | null>;
  set: (on: boolean) => void;
}) {
  return (
    <label className="line">
      <span className="line-name">{name}</span>
      <input
        type="checkbox"
        className="line-control"
        ref={box}
        checked={on}
        onChange={(event) => set(event.target.checked)}
      />
      <small>{about}</small>
    </label>
  );
}

function NewSettings({
  theme,
  setTheme,
  notify,
  setNotify,
  settings,
  save,
  health,
  checking,
  check,
  look,
}: PageProps) {
  return (
    <div className="settings-page">
      <section>
        <Line name="Appearance">
          <span className="seg" role="radiogroup" aria-label="Appearance">
            {THEMES.map(([value, name]) => (
              <label key={value}>
                <input
                  type="radio"
                  name="theme"
                  value={value}
                  checked={theme === value}
                  ref={theme === value ? startsHere : undefined}
                  onChange={() => setTheme(value)}
                />
                {name}
              </label>
            ))}
          </span>
        </Line>
        <Check
          name="New look (preview)"
          about="Changes at once, and nothing you wrote or opened is lost."
          on
          box={look}
          set={(on) => chooseLook(on ? "new" : "old")}
        />
        <Check
          name="Desktop notifications"
          about={NOTIFY_ABOUT}
          on={notify}
          set={setNotify}
        />
      </section>
      <section>
        <h3>New sessions start with</h3>
        <Line name="Agent">
          <span className="chip strong">
            <select
              aria-label="Default agent"
              value={settings.default_player}
              onChange={(event) => save({ default_player: event.target.value })}
            >
              {AGENTS.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.name}
                </option>
              ))}
            </select>
          </span>
        </Line>
        <Line
          name="Access"
          about={`${agentName(settings.default_player)}: ${accessText(settings.default_player, settings.permission)} Other agents differ, and the page of a new session says how.`}
        >
          <span className="chip">
            <select
              aria-label="Access: Default permissions"
              value={settings.permission}
              onChange={(event) => save({ permission: event.target.value })}
            >
              {ACCESS_LEVELS.map((level) => (
                <option key={level} value={level}>
                  {accessName(level)}
                </option>
              ))}
            </select>
          </span>
        </Line>
      </section>
      <AgentTable health={health} checking={checking} check={check} />
      <p className="settings-note">
        OpenRouter is paid by its own credit, apart from any subscription. Its
        key is typed in a terminal, never in this window, and kept in the key
        store of your system.
      </p>
      <section aria-labelledby="keys-title">
        <h3 id="keys-title">Keys</h3>
        <dl className="keys">
          {KEYS.map(([does, keys]) => (
            <div key={does}>
              <dt>{does}</dt>
              <dd>
                <kbd>{keys.replaceAll("+", " ")}</kbd>
              </dd>
            </div>
          ))}
        </dl>
      </section>
    </div>
  );
}

function OldSettings({
  theme,
  setTheme,
  notify,
  setNotify,
  settings,
  save,
  look,
}: PageProps) {
  return (
    <>
      <label className="field">
        Appearance
        <select
          aria-label="Appearance"
          value={theme}
          onChange={(event) => setTheme(event.target.value as Theme)}
        >
          <option value="system">Follow system</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </label>
      <label className="check-field">
        <input
          type="checkbox"
          ref={look}
          checked={false}
          onChange={(event) => chooseLook(event.target.checked ? "new" : "old")}
        />
        <span>
          <strong>New look (preview)</strong>
          <small>
            Changes at once, and nothing you wrote or opened is lost.
          </small>
        </span>
      </label>
      <label className="check-field">
        <input
          type="checkbox"
          checked={notify}
          onChange={(event) => setNotify(event.target.checked)}
        />
        <span>
          <strong>Desktop notifications</strong>
          <small>{NOTIFY_ABOUT}</small>
        </span>
      </label>
      <label className="field">
        Default agent
        <select
          value={settings.default_player}
          onChange={(event) => save({ default_player: event.target.value })}
        >
          {AGENTS.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        Default permissions
        <select
          value={settings.permission}
          onChange={(event) => save({ permission: event.target.value })}
        >
          {ACCESS_LEVELS.map((level) => (
            <option key={level} value={level}>
              {accessName(level)}
            </option>
          ))}
        </select>
      </label>
      <p className="field-help">
        {agentName(settings.default_player)}:{" "}
        {accessText(settings.default_player, settings.permission)} Other agents
        differ; each new session says how.
      </p>
      <div className="settings-section">
        <h3>OpenRouter access</h3>
        <p>
          {settings.openrouter_key_present
            ? "A key is saved in your OS credential manager."
            : "No key is configured. Enter it privately in a terminal:"}
        </p>
        {!settings.openrouter_key_present && (
          <code>orchestra openrouter-key</code>
        )}
        <p className="field-help">
          API credits are separate from agent subscriptions. Keys are never
          entered in this window.
        </p>
      </div>
      <div className="settings-shortcuts">
        <span>
          Open folder<kbd>{shortcut("O")}</kbd>
        </span>
        <span>
          New session<kbd>{shortcut("N")}</kbd>
        </span>
        <span>
          What needs you<kbd>F8</kbd>
        </span>
        <span>
          Switch project<kbd>{shortcut("K")}</kbd>
        </span>
        <span>
          Choose agent<kbd>{shortcut("Shift+P")}</kbd>
        </span>
        <span>
          Stop turn<kbd>Esc</kbd>
        </span>
      </div>
    </>
  );
}
