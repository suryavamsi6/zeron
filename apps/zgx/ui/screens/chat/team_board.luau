--!strict

local ds = require("@ds")
local locale = require("@ds/locale")
local store = require("@app/screens/chat/store")

return ui.component(function(p: { session: string }): Node
	local view = ui.use_state(nil :: any)
	local limit = ui.use_state(8)
	local busy = ui.use_state(false)
	local current = true

	local function read()
		if not current or busy:peek() then return end
		busy:set(true)
		store.native_team_board(p.session):after(function(board: any)
			if not current then return end
			busy:set(false)
			view:set(if type(board) == "table" and type(board.tasks) == "table" then board else nil)
		end, function()
			if current then busy:set(false) end
		end)
	end

	ui.effect(function()
		return function() current = false end
	end)
	ui.effect(function()
		local session = store.session:get()
		if session and session.id == p.session then
			-- Refresh at turn edges; while a team is running, the button
			-- also reads updates that never entered the visible transcript.
			local _running = session.running
			read()
		end
	end)

	local count = ui.computed(function(): number
		local board = view:get()
		return if board then #board.tasks else 0
	end)
	local rows = ui.computed(function(): { any }
		local board = view:get()
		if not board then return {} end
		local result = {}
		local subjects = {}
		for _, task in board.tasks do
			subjects[task.id] = task.subject
		end
		for i = 1, math.min(limit:get(), #board.tasks) do
			local task = board.tasks[i]
			local blockers = {}
			for _, id in task.blockedBy do
				table.insert(blockers, subjects[id] or id)
			end
			table.insert(result, {
				id = task.id, subject = task.subject, owner = task.ownerName, blockers = blockers,
				overlap = #task.writeScopeWarnings > 0,
				status = if task.status == "completed" then "done"
					elseif task.status == "in_progress" then "active" elseif task.ready then "ready" else "blocked",
			})
		end
		return result
	end)

	return ui.show(function(): boolean
		local board = view:get()
		-- A new/off empty board is deliberately quiet.
		return board ~= nil and (board.enabled == true or count:get() > 0 or board.failure ~= nil)
	end, ui.column {
		w_full = true, px = "$space.2", py = "$space.1", gap = "$space.1",
		ui.div { w_full = true, h = 1, bg = "$zeron.settings.rule" },
		ui.row {
			w_full = true, items = "center", gap = "$space.1",
			ui.text { ui.t("chat.team_board.title"), grow = 1, text_size = "$font.size.sm" },
			ui.text {
				function(): string
					local board = view:get()
					return locale.s(if board and board.enabled then "chat.team_board.on" else "chat.team_board.off")
				end,
				text_size = "$font.size.xs", color = "$text.secondary",
			},
			ds.Button {
				label = ui.t("chat.team_board.refresh"), size = "sm", tone = "secondary",
				disabled = busy, on_click = read, ui.t("chat.team_board.refresh"),
			},
		},
		ui.show(function(): boolean
			local board = view:get()
			return board ~= nil and board.failure ~= nil
		end, ui.text { ui.t("chat.team_board.failure"), text_size = "$font.size.xs" }),
		ui.show(function(): boolean
			local board = view:get()
			return board ~= nil and board.enabled == true and board.failure == nil and count:get() == 0
		end, ui.text { ui.t("chat.team_board.empty"), text_size = "$font.size.xs" }),
		ui.each(rows, function(_task: any, _i: number, row: State<any>): Node
			return ui.column {
				w_full = true, gap = "$space.1",
				ui.row {
					w_full = true, gap = "$space.1",
					ui.text { function(): string return row:get().subject end, literal = true, grow = 1, min_w = 0, truncate = true, text_size = "$font.size.sm" },
					ui.text { function(): string return locale.s("chat.team_board." .. row:get().status) end, text_size = "$font.size.xs", color = "$text.secondary" },
				},
				ui.show(function(): boolean return row:get().owner ~= nil end, ui.text {
					function(): string return locale.s("chat.team_board.owner", { name = row:get().owner or "" }) end,
					literal = true, truncate = true, text_size = "$font.size.xs", color = "$text.tertiary",
				}),
				ui.show(function(): boolean return #row:get().blockers > 0 end, ui.text {
					function(): string return locale.s("chat.team_board.blockers", { tasks = table.concat(row:get().blockers, ", ") }) end,
					literal = true, truncate = true, text_size = "$font.size.xs", color = "$text.tertiary",
				}),
				ui.show(function(): boolean return row:get().overlap end, ui.text { ui.t("chat.team_board.overlap"), text_size = "$font.size.xs" }),
			}
		end, { key = function(task: any): string return task.id end, w_full = true }),
		ui.show(function(): boolean return count:get() > limit:get() end, ds.Button {
			label = ui.t("chat.team_board.more"), size = "sm", tone = "secondary",
			on_click = function() limit:set(limit:peek() + 8) end, ui.t("chat.team_board.more"),
		}),
	})
end)
