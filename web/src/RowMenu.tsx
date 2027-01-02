import type { ReactNode } from "react";
import { Ellipsis } from "lucide-react";
import { Menu, MenuList } from "./Menu";

/** One thing that can be done. Where it can't be done now, it says why and stays in the menu. */
export type RowAction = {
  name: string;
  about?: string;
  /** Why not; empty when it can be done. */
  not?: string;
  danger?: boolean;
  act: () => void;
};

/** A row of the sidebar with a button for what else can be done with it. */
export function RowMenu({
  label,
  actions,
  children,
}: {
  /** Whose menu it is, for the accessible name. */
  label: string;
  actions: readonly RowAction[];
  children: ReactNode;
}) {
  return (
    <div className="rail-row">
      {children}
      <Menu
        label="More"
        text={label}
        icon={<Ellipsis size={16} aria-hidden="true" />}
      >
        {(close) => (
          <MenuList label={label}>
            {actions.map(({ name, about, not, danger, act }) => (
              <button
                key={name}
                type="button"
                role="menuitem"
                tabIndex={-1}
                className={`menu-choice row-action ${danger ? "danger" : ""}`}
                aria-disabled={Boolean(not)}
                onClick={() => {
                  if (not) return;
                  close();
                  act();
                }}
              >
                <span className="menu-name">{name}</span>
                {(not || about) && (
                  <span className="menu-about">{not || about}</span>
                )}
              </button>
            ))}
          </MenuList>
        )}
      </Menu>
    </div>
  );
}
