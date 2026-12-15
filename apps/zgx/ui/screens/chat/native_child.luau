--!strict

local ds = require("@ds")
local lanes = require("@app/screens/chat/lanes")
local store = require("@app/screens/chat/store")

return ui.component(function(p: { parent: string, child: string }): Node
	local draft = ui.use_state("")
	local available = ui.use_state(false)
	local busy = ui.use_state(false)
	local ended = ui.use_state(false)
	ui.effect(function()
		local running = false
		for _, lane in lanes.subagents() do
			if lane.ref == p.child and lane.status == "running" then
				running = true
				break
			end
		end
		available:set(false)
		if not running then
			ended:set(false)
			return
		end
		local current = true
		store.native_child_control(p.parent, p.child, "available"):after(function(result: any)
			if current then
				available:set(result == true)
			end
		end, function() end)
		return function() current = false end
	end)
	local function run(action: string)
		if busy:peek() or not available:peek() or ended:peek() then
			return
		end
		local text = if action == "steer" then draft:peek() else nil
		if text and string.match(text, "^%s*$") then
			return
		end
		busy:set(true)
		store.native_child_control(p.parent, p.child, action, text):after(function()
			if text and draft:peek() == text then
				draft:set("")
			elseif action == "interrupt" then
				ended:set(true)
			end
			busy:set(false)
		end, function()
			busy:set(false)
			ds.toast.show { title = ui.t("chat.lane_tab.worker_error"), tone = "warning" }
		end)
	end
	return ui.show(function(): boolean return available:get() and not ended:get() end, ui.row {
		w_full = true, gap = 6, px = "$space.3", py = "$space.2", items = "center",
		ds.TextField { name = ui.t("chat.lane_tab.worker_message"), value = draft, grow = 1, min_w = 0, size = "sm" },
		ds.Button {
			label = ui.t("chat.lane_tab.worker_send"), tone = "secondary", size = "sm",
			disabled = function(): boolean return busy:get() or string.match(draft:get(), "^%s*$") ~= nil end,
			on_click = function() run("steer") end,
			ui.t("chat.lane_tab.worker_send"),
		},
		ds.Button {
			label = ui.t("chat.lane_tab.worker_stop"), tone = "secondary", size = "sm",
			disabled = busy,
			on_click = function() run("interrupt") end,
			ui.t("chat.lane_tab.worker_stop"),
		},
	})
end)
