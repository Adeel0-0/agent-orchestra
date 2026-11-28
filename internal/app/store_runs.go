package app

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// Phase 6 runs: a race or relay that groups several sessions of one project.

const runsSchema = `
CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id),
    kind TEXT NOT NULL, status TEXT NOT NULL, state TEXT NOT NULL,
    created REAL NOT NULL, updated REAL NOT NULL);
`

// Run statuses. "running" becomes "interrupted" when the server restarts.
const (
	runRunning     = "running"
	runDone        = "done"
	runFailed      = "failed"
	runCancelled   = "cancelled"
	runInterrupted = "interrupted"
	runKept        = "kept"
	runKeeping     = "keeping" // a Keep is merging the winner right now
)

// PlayerSpec is one agent slot: a player, an optional model, and the slots to fall
// back to, in order, when a turn ends because of a quota or rate limit.
type PlayerSpec struct {
	Player   string       `json:"player"`
	Model    *string      `json:"model"`
	Fallback []PlayerSpec `json:"fallback,omitempty"`
}

// RunMember is one session in a run. A member replaced by a fallback stays listed
// with Active=false.
type RunMember struct {
	SessionID string  `json:"session_id"`
	Role      string  `json:"role"` // entrant | implementer | reviewer
	Slot      int     `json:"slot"` // entrant number, 0 for relay roles
	Player    string  `json:"player"`
	Model     *string `json:"model"`
	Worktree  string  `json:"worktree"`
	Active    bool    `json:"active"`
}

// RunRound is one implement-and-review round of a relay.
type RunRound struct {
	Round       int    `json:"round"`
	Implementer string `json:"implementer"`
	Reviewer    string `json:"reviewer"`
	Verdict     string `json:"verdict"` // approve | changes | none
	Review      string `json:"review"`
}

// VerifyOutcome is a verification result recorded on a run.
type VerifyOutcome struct {
	OK      bool   `json:"ok"`
	Message string `json:"message"`
}

// RunState is everything about a run except its id, kind and status.
type RunState struct {
	Prompt    string                   `json:"prompt"`
	MaxRounds int                      `json:"max_rounds,omitempty"`
	Members   []RunMember              `json:"members"`
	Rounds    []RunRound               `json:"rounds"`
	Verify    map[string]VerifyOutcome `json:"verify"`
	Winner    string                   `json:"winner,omitempty"`
	Error     string                   `json:"error,omitempty"`
	Notes     []string                 `json:"notes"`
}

// Run is one row of the runs table.
type Run struct {
	ID        string   `json:"id"`
	ProjectID string   `json:"project_id"`
	Kind      string   `json:"kind"`
	Status    string   `json:"status"`
	State     RunState `json:"state"`
	Created   float64  `json:"created"`
	Updated   float64  `json:"updated"`
}

func (st *RunState) normalize() {
	if st.Members == nil {
		st.Members = []RunMember{}
	}
	if st.Rounds == nil {
		st.Rounds = []RunRound{}
	}
	if st.Verify == nil {
		st.Verify = map[string]VerifyOutcome{}
	}
	if st.Notes == nil {
		st.Notes = []string{}
	}
}

// CreateRun inserts a running run.
func (s *Store) CreateRun(pid, kind string, state RunState) (Run, error) {
	if _, err := s.Project(pid); err != nil {
		return Run{}, err
	}
	state.normalize()
	raw, err := json.Marshal(state)
	if err != nil {
		return Run{}, err
	}
	id, now := model.RandomHex(16), model.Now()
	err = s.tx(func(tx *sql.Tx) error {
		_, err := tx.Exec("INSERT INTO runs VALUES (?,?,?,?,?,?,?)", id, pid, kind, runRunning, string(raw), now, now)
		return err
	})
	if err != nil {
		return Run{}, err
	}
	return s.Run(id)
}

// SaveRun replaces a run's status and state.
func (s *Store) SaveRun(id, status string, state RunState) error {
	state.normalize()
	raw, err := json.Marshal(state)
	if err != nil {
		return err
	}
	return s.tx(func(tx *sql.Tx) error {
		res, err := tx.Exec("UPDATE runs SET status=?,state=?,updated=? WHERE id=?", status, string(raw), model.Now(), id)
		if err != nil {
			return err
		}
		if n, _ := res.RowsAffected(); n == 0 {
			return notFound("Unknown run")
		}
		return nil
	})
}

func scanRun(r scanner) (Run, error) {
	var x Run
	var raw string
	if err := r.Scan(&x.ID, &x.ProjectID, &x.Kind, &x.Status, &raw, &x.Created, &x.Updated); err != nil {
		return x, err
	}
	if err := json.Unmarshal([]byte(raw), &x.State); err != nil {
		return x, err
	}
	x.State.normalize()
	return x, nil
}

// Run returns one run or a NotFoundError.
func (s *Store) Run(id string) (Run, error) {
	var x Run
	err := s.query(func(c *sql.Conn) error {
		var err error
		x, err = scanRun(c.QueryRowContext(context.Background(),
			"SELECT id,project_id,kind,status,state,created,updated FROM runs WHERE id=?", id))
		return err
	})
	if errors.Is(err, sql.ErrNoRows) {
		return x, notFound("Unknown run")
	}
	return x, err
}

// Runs lists a project's runs, newest first.
func (s *Store) Runs(pid string) ([]Run, error) {
	if _, err := s.Project(pid); err != nil {
		return nil, err
	}
	list := []Run{}
	err := s.query(func(c *sql.Conn) error {
		rows, err := c.QueryContext(context.Background(),
			"SELECT id,project_id,kind,status,state,created,updated FROM runs WHERE project_id=? ORDER BY created DESC", pid)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			x, err := scanRun(rows)
			if err != nil {
				return err
			}
			list = append(list, x)
		}
		return rows.Err()
	})
	return list, err
}

// ClaimRun moves a run from one status to another atomically. It reports false when
// the run was not in status from (someone else claimed it first).
func (s *Store) ClaimRun(id, from, to string) (bool, error) {
	claimed := false
	err := s.tx(func(tx *sql.Tx) error {
		res, err := tx.Exec("UPDATE runs SET status=?,updated=? WHERE id=? AND status=?", to, model.Now(), id, from)
		if err != nil {
			return err
		}
		n, _ := res.RowsAffected()
		claimed = n == 1
		return nil
	})
	return claimed, err
}

// ActiveRun returns the id of a project's running run, or "".
func (s *Store) ActiveRun(pid string) (string, error) {
	var id string
	err := s.query(func(c *sql.Conn) error {
		return c.QueryRowContext(context.Background(),
			"SELECT id FROM runs WHERE project_id=? AND status IN (?,?) LIMIT 1", pid, runRunning, runKeeping).Scan(&id)
	})
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return id, err
}

// CloseSessionsIn marks every open session working in worktree as status (merged or
// discarded): the folder is gone, so none of them can run again.
func (s *Store) CloseSessionsIn(worktree, status string) error {
	return s.tx(func(tx *sql.Tx) error {
		_, err := tx.Exec("UPDATE sessions SET status=?,updated=? WHERE worktree=? AND status NOT IN (?,?)",
			status, model.Now(), worktree, statusMerged, statusDiscarded)
		return err
	})
}

// interruptRuns marks runs that were running when the server stopped.
func (s *Store) interruptRuns() error {
	return s.tx(func(tx *sql.Tx) error {
		if _, err := tx.Exec("UPDATE runs SET status=?,updated=? WHERE status=?", runInterrupted, model.Now(), runRunning); err != nil {
			return err
		}
		// A Keep cut short by a restart: the race finished, so it can be kept again.
		_, err := tx.Exec("UPDATE runs SET status=?,updated=? WHERE status=?", runDone, model.Now(), runKeeping)
		return err
	})
}
