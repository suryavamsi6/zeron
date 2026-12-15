local ds = require("@ds")
ds.setup()
local store = require("@app/screens/chat/store")
local TeamBoard = require("@app/screens/chat/team_board")
local SessionLanes = require("@ds/session_lanes")

local tasks = {
	{ id = "task-1", subject = "Verify platform build", ownerName = "build-worker", status = "in_progress",
		blockedBy = {}, writeScopeWarnings = { "overlap" }, ready = true },
	{ id = "task-2", subject = "Inspect release checks", status = "pending",
		blockedBy = { "task-1" }, writeScopeWarnings = {}, ready = false },
}
local board = nil
local calls = ui.state("team_board_calls", "")
local store_stub = store :: any
store_stub.native_team_board = function(session)
	calls:set(calls:peek() .. session .. ";")
	return { after = function(_, ok) ok(if session == "root" then board else nil) end }
end
local function select(id: string, running: boolean)
	store.session:set({ id = id, state = "ready", harness = "deepseek", running = running })
end
ui.command { id = "enabled", title = "Enabled", run = function()
	board = { enabled = true, tasks = tasks }
	select("root", true)
end }
ui.command { id = "disabled", title = "Disabled", run = function()
	board = { enabled = false, tasks = tasks }
	select("root", false)
end }
ui.command { id = "failed", title = "Failed", run = function()
	board = { enabled = false, failure = "projection_failed", tasks = {} }
	select("root", false)
end }
ui.command { id = "other", title = "Another chat", run = function() select("different-root", false) end }
select("root", false)

return ui.column {
	w_full = true, h_full = true,
	SessionLanes {
		session = function() local s = store.session:get(); return if s then s.id else nil end,
		side = function() return {} end, subagents = function() return {} end,
		on_new = function() end, on_fork = function() end, on_open_side = function() end,
		on_open_subagent = function() end,
		team_board = ui.presence(function(): string return (store.session:get() :: any).id end,
			function(id: string): Node return TeamBoard { session = id } end),
	},
}
