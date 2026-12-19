-- The host sets this only for OMP-only builds. Existing session IDs are untouched.
local ds = require("@ds")
local T = require("@ds/transcript")
local only = ui.shared("edition.omp_only", false)

local M = {}
function M.enabled(): boolean
	return only:get()
end

function M.archived(catalog: any, session: any): boolean
	if not M.enabled() then
		return false
	end
	local id = T.session_harness(catalog, session)
	return id ~= nil and id ~= "omp"
end

function M.notice(): Node
	return ui.column {
		id = "omp-archived-chat",
		w_full = true,
		p = "$space.3",
		ds.Hint { ui.t("chat.composer.omp_archived") },
	}
end

return M
