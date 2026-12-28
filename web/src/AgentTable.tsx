import { useEffect, useRef, useState } from "react";
import { Check } from "lucide-react";
import { agentRows, type Fix } from "./agents";
import type { Health } from "./types";

const SAID_MS = 2000;

/** What to run in a terminal, whole, and a button that copies it. Where the page may not
 * write to the clipboard, it selects the command instead. */
function FixCell({ fix }: { fix: Fix }) {
  const command = useRef<HTMLElement>(null),
    [said, setSaid] = useState("");
  useEffect(() => {
    if (!said) return;
    const timer = setTimeout(() => setSaid(""), SAID_MS);
    return () => clearTimeout(timer);
  }, [said]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(fix.command!);
      setSaid("Copied");
    } catch {
      if (command.current) getSelection()?.selectAllChildren(command.current);
      setSaid("Selected");
    }
  }
  if (fix.command === null) return <span className="fix">{fix.note}</span>;
  return (
    <span className="fix">
      <span className="fix-words">
        Run <FixCommand box={command} fix={fix} />
      </span>
      <button
        type="button"
        className="link-button fix-copy"
        aria-label={`Copy ${fix.command}`}
        onClick={() => void copy()}
      >
        {said || "Copy"}
      </button>
      <span className="unseen" role="status">
        {said}
      </span>
    </span>
  );
}

/** The command in its own letters, and what else to do. */
export function FixCommand({
  fix,
  box,
}: {
  fix: Fix;
  box?: React.Ref<HTMLElement>;
}) {
  return (
    <>
      <code ref={box}>{fix.command}</code>
      {fix.note &&
        (fix.note.startsWith("then ") ? `, ${fix.note}` : ` (${fix.note})`)}
    </>
  );
}

/** The agents of this computer: who is ready, what is missing, and the command that helps. */
export function AgentTable({
  health,
  checking,
  check,
}: {
  health: readonly Health[];
  checking: boolean;
  check: () => void;
}) {
  return (
    <section className="agents" aria-labelledby="agents-title">
      <div className="agents-heading">
        <h2 id="agents-title">Agents on this computer</h2>
        <button
          type="button"
          className="link-button"
          // Not disabled: the keyboard would lose its place.
          aria-disabled={checking}
          onClick={() => !checking && check()}
        >
          {checking ? "Checking…" : "Check again"}
        </button>
      </div>
      <table aria-busy={checking}>
        <colgroup>
          <col className="agent-name" />
          <col className="agent-word" />
          <col />
        </colgroup>
        <thead className="unseen">
          <tr>
            <th>Agent</th>
            <th>State</th>
            <th>More</th>
          </tr>
        </thead>
        <tbody>
          {agentRows(health, checking).map((row) => (
            <tr key={row.id} className={row.ready ? "ready" : undefined}>
              <th scope="row">{row.name}</th>
              <td className="agent-state">
                {row.word === "Ready" && <Check size={14} aria-hidden="true" />}
                {row.word}
              </td>
              <td>
                {row.fix ? (
                  <FixCell fix={row.fix} />
                ) : (
                  <span className="agent-about">{row.about}</span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
