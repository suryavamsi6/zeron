-- DSH owns the goal and its lifecycle. Menu actions only draft native commands:
-- a new objective or resume can start many model rounds, so Send stays explicit.
local ds = require("@ds")
local Dropdown = require("@ds/dropdown")
local locale = require("@ds/locale")

local M = {}

-- The space keeps the slash picker closed. A bare /goal reads status; the same
-- prefix followed by an objective creates a goal. "status" is not a subcommand.
local drafts: { [string]: string } = {
	status = "/goal ",
	create = "/goal ",
	edit = "/goal edit ",
	pause = "/goal pause",
	resume = "/goal resume",
	clear = "/goal clear",
}

function M.menu(available: () -> boolean, stage: (string) -> ()): Node
	local choice = ui.use_state(nil :: string?)
	return ui.show(available, ds.Dropdown {
		value = choice,
		search = false,
		placement = { side = "top", align = "end", offset = 6 },
		items = function(): { Dropdown.Item }
			return {
				{ value = "status", label = locale.s("chat.deepseek_goals.status"), icon = "info-circle" },
				{ value = "create", label = locale.s("chat.deepseek_goals.create"), icon = "plus" },
				{ value = "edit", label = locale.s("chat.deepseek_goals.edit"), icon = "pen" },
				{ value = "pause", label = locale.s("chat.deepseek_goals.pause"), icon = "stop" },
				{ value = "resume", label = locale.s("chat.deepseek_goals.resume"), icon = "action-play" },
				{ value = "clear", label = locale.s("chat.deepseek_goals.clear"), icon = "trash-bin-minimalistic" },
			}
		end,
		trigger = function(menu: Dropdown.Menu): Node
			return ds.Button {
				tone = "secondary",
				shape = "pill",
				size = "sm",
				icon = true,
				label = ui.t("chat.deepseek_goals.label"),
				on_click = menu.toggle,
				ds.Icon { name = "flag", size = 16 },
			}
		end,
		on_choose = function(action: string)
			choice:set(nil)
			local command = drafts[action]
			if command and available() then
				stage(command)
			end
		end,
	})
end

return M
