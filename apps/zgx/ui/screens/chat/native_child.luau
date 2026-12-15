--!strict

local ds = require("@ds")
local lanes = require("@app/screens/chat/lanes")
local store = require("@app/screens/chat/store")

-- Transcript visibility is not permission to send. Ask the parent engine for
-- this exact live child, and never fall back to interrupting the parent.
return ui.component(function(p: { parent: string, child: string, frozen_slot: string? }): Node
	local draft = ui.use_state("")
	local available = ui.use_state(false)
	local busy = ui.use_state(false)
	local outcome = ui.use_state(nil :: string?)
	local generation = 0
	local active = false
	local frozen = p.frozen_slot
	ui.on_cleanup(function()
		generation += 1
	end)
	ui.effect(function()
		local status: string? = nil
		local parent = store.session:get()
		if parent and parent.id == p.parent and parent.harness == "pi" then
			for _, lane in lanes.subagents() do
				if lane.ref == p.child then
					status = lane.status
					break
				end
			end
		end
		if outcome:peek() ~= status then
			outcome:set(status)
		end
		local running = status == "running"
		-- Other workers and streaming output can republish the lane list.
		if running == active then
			return
		end
		active = running
		generation += 1
		available:set(false)
		busy:set(false)
		if not active then
			return
		end
		-- A follow-up can revive a tab previously opened from a snapshot.
		if frozen then
			lanes.watch(frozen, p.child, false, p.parent)
			frozen = nil
		end
		local current = generation
		store.native_child_control(p.parent, p.child, "available"):after(function(result: any)
			if current == generation then
				available:set(result == true)
			end
		end, function() end)
	end)
	local function run(action: string)
		if busy:peek() or not available:peek() then
			return
		end
		local text = if action == "steer" then draft:peek() else nil
		if text and not string.find(text, "%S") then
			return
		end
		local current = generation
		busy:set(true)
		local function finish(ok: any)
			if current ~= generation then
				return
			end
			busy:set(false)
			if ok ~= true then
				ds.toast.show { title = ui.t("chat.lane_tab.worker_error"), tone = "warning" }
			elseif action == "interrupt" then
				available:set(false)
			elseif draft:peek() == text then
				draft:set("")
			end
		end
		store.native_child_control(p.parent, p.child, action, text):after(finish, function()
			finish(false)
		end)
	end
	local function send()
		run("steer")
	end
	local controls = ui.show(function(): boolean return available:get() end, ui.row {
		w_full = true, shrink = 0, gap = "$space.2", px = "$space.3", py = "$space.2", items = "center",
		ds.TextField {
			name = ui.t("chat.lane_tab.worker_message"),
			placeholder = ui.t("chat.lane_tab.worker_message"),
			value = draft, grow = 1, size = "sm",
			-- on_commit fires on blur too, including before a Stop click.
			on_key = function(e: any): boolean
				if e.key ~= "Enter" then
					return false
				end
				if not e["repeat"] then
					send()
				end
				return true
			end,
		},
		ds.Button {
			label = ui.t("chat.lane_tab.worker_send"), tone = "secondary", size = "sm",
			disabled = function(): boolean return busy:get() or string.find(draft:get(), "%S") == nil end,
			on_click = send,
			ui.t("chat.lane_tab.worker_send"),
		},
		ds.Button {
			label = ui.t("chat.lane_tab.worker_stop"), tone = "secondary", size = "sm",
			disabled = busy,
			on_click = function() run("interrupt") end,
			ui.t("chat.lane_tab.worker_stop"),
		},
	})
	return ui.column {
		w_full = true,
		shrink = 0,
		controls,
		ui.show(function(): boolean
			local state = outcome:get()
			return state == "interrupted" or state == "failed"
		end, ui.text {
			function(): string
				return ui.t(if outcome:get() == "failed" then "chat.lane_tab.worker_failed" else "chat.lane_tab.worker_interrupted"):get()
			end,
			id = "worker-outcome", px = "$space.3", py = "$space.2",
			color = "$text.secondary", text_size = "$font.size.sm",
		}),
	}
end)
