-- Native, in-flow presentation. The session owns all GitHub reads/writes
-- and supplies only real stages and evidence to this view.
local Button = require("@self/button")
local Motion = require("@self/motion")
local Tooltip = require("@self/tooltip")

local baseInk = "$text.primary"
local muted = "$text.secondary"
local green = "$zeron.tone.success.ink"
local amber = "$zeron.tone.warning.ink"
local blue = "$zeron.tone.info.ink"
local blueWash = "$zeron.tone.info.wash"
local blueEdge = "$zeron.tone.info.edge"
local teal = "$zeron.visual.series.teal"
local purple = "$zeron.pr.merged"
local frames, frameMs = 4, 64
local alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"

local M = {}

function M.scramble(value: string, frame: number?): string
	if frame == nil or frame >= frames then return value end
	local ordinal = 0
	return (string.gsub(value, "[A-Za-z]+", function(word)
		local visible = math.floor(#word * frame / frames)
		return (string.gsub(word, "[A-Za-z]", function(letter)
			ordinal += 1
			visible -= 1
			if visible >= 0 then return letter end
			local at = (ordinal * 17 + frame * 11 + string.byte(letter)) % #alphabet + 1
			if string.upper(letter) == string.sub(alphabet, at, at) then at = at % #alphabet + 1 end
			return string.sub(alphabet, at, at)
		end))
	end))
end

local function small(value, color, extra)
	local props = extra or {}
	props[1] = value
	props.literal = true
	props.color = color or muted
	props.text_size = "$font.size.xs"
	props.line_height = "$font.line.xs"
	return ui.text(props)
end

local function branchTag(value, head, id)
	return ui.row {
		id = id, rounded = "$radius.sm", bg = if head then blueWash else "$surface.sunken",
		min_w = 0, max_w = "100%", px = "$space.1", py = ui.raw(2, "compact inline branch label"),
		small(value, if head then blue else muted, { font = "$font.mono", min_w = 0, wrap = true }),
	}
end

-- Each segment is clipped to its real row's bounds. Edges use only the
-- supplied Git parent OIDs, not list adjacency or labels. A single cubic
-- inherited by both adjoining rows keeps the join tangent continuous.
local function rail(rows, edges, index, publishedTone)
	local node = rows[index]
	local function x(lane) return 10 + 16 * lane end
	return ui.canvas {
		w = 50, self = "stretch", shrink = 0, aria_hidden = true, pointer_events = "none",
		draw = function(c, _, h)
			if h <= 0 then return end
			for _, edge in ipairs(edges) do
				if edge.from <= index and edge.to >= index then
					local y0 = if edge.from == index then h / 2 else 0
					local y1 = if edge.to == index then h / 2 else h
					local length = edge.to - edge.from
					local t0 = (index - edge.from + y0 / h - 0.5) / length
					local t1 = (index - edge.from + y1 / h - 0.5) / length
					local x0, change = x(rows[edge.from].lane), x(rows[edge.to].lane) - x(rows[edge.from].lane)
					local function curve(t) return x0 + change * t * t * (3 - 2 * t) end
					local function slope(t) return 6 * change * t * (1 - t) end
					local dx, dy = (t1 - t0) / 3, (y1 - y0) / 3
					local path = ui.path():move(curve(t0), y0)
					c:stroke(path:cubic(curve(t0) + slope(t0) * dx, y0 + dy,
						curve(t1) - slope(t1) * dx, y1 - dy, curve(t1), y1),
						if rows[edge.from].lane == 1 then (if publishedTone() == purple then "$zeron.tone.accent.edge" else blueEdge) else "$border.strong", 1)
				end
			end
			local ink = if node.lane == 0 then muted elseif node.lane == 2 then teal elseif publishedTone() == purple then purple else blue
			c:fill(ui.path():arc(x(node.lane), h / 2, 3.5, 0, 360), ink)
		end,
	}
end

local function graphRow(rows, edges, index, compact, publishedTone)
	local node = rows[index]
	return ui.row {
		id = "native-pr-commit-" .. tostring(index), w_full = true, min_w = 0, min_h = 28,
		items = "center", gap = "$space.2", hover = { bg = "$hover" },
		rail(rows, edges, index, publishedTone),
		ui.row {
			grow = 1, min_w = 0, gap = "$space.2", items = "center", wrap = true,
			ui.text {
				node.title, literal = true, min_w = 0, wrap = true,
				color = if node.lane == 1 then baseInk else muted,
				text_size = "$font.size.sm", line_height = "$font.line.sm",
			},
			if node.ref then branchTag(node.ref, node.lane ~= 0) else nil,
		},
		small(node.sha, muted, { font = "$font.mono", shrink = 0 }),
		if node.author ~= "" then ui.show(function() return not compact:get() end,
			ui.row {
				min_w = 50, max_w = 84, shrink = 0, justify = "end",
				tooltip = Tooltip.of(node.authorFull),
				small(node.author, muted, { min_w = 0, wrap = true }),
			}) else nil,
	}
end

-- An explicit blue semantic action, independent of the app's default violet
-- accent. The themed palette continues to resolve under custom themes.
local function createButton(id, onClick, disabled, tooltip, label, secondary, tone)
	local props = {
		id = id, h = 26, min_h = 26, min_w = if secondary then 82 else 130, px = "$space.2", shrink = 0,
		justify = "center", items = "center", rounded = "$radius.full", cursor = "pointer",
		bg = if secondary then "$popover.bg" else blueWash, border = 1,
		border_color = if secondary then "$border" else blueEdge,
		hover = { bg = "$hover" }, active = { bg = "$zeron.secondary.hover" },
		disabled = disabled, on_click = onClick, label = label or "Create pull request",
		tooltip = if tooltip then Tooltip.of(tooltip) else nil,
		ui.text {
			label or "Create pull request", literal = true, wrap = false, font = "$font.sans",
			aria_hidden = true, color = tone or (if secondary then baseInk else blue),
			weight = "$font.weight.medium", text_size = "$font.size.sm",
		},
	}
	return ui.button(props)
end

local function optionalText(s, max)
	return type(s) == "string" and #s > 0 and #s <= max and not string.find(s, "[%z%c]")
end

function M.card(props)
	local function model()
		return props.model() or {}
	end
	local function verifiedURL(value, row)
		local href = if type(value) == "table" then value.url else value
		if type(href) ~= "string" or #href > 200 or type(row.repo) ~= "string" then return nil end
		local actual = string.match(href, "^https://github%.com/([A-Za-z0-9%-]+/[A-Za-z0-9_%.%-]+)/pull/[1-9]%d*$")
		return if actual and string.lower(actual) == string.lower(row.repo) then href else nil
	end
	local function stage()
		local row = model()
		if row.stage == "created" and not verifiedURL(row.result, row) then return "error" end
		return row.stage or "idle"
	end
	local function visible()
		return stage() ~= "idle"
	end
	local function canOpen()
		local row = model()
		return verifiedURL(row.existing, row) ~= nil or verifiedURL(row.result, row) ~= nil
	end
	local compact = ui.use_state(false)
	local function published()
		return canOpen() and (stage() == "created" or stage() == "ready")
	end
	local function verifiedStatus()
		local row = model()
		if not published() or type(row.status) ~= "table" or row.status.state ~= "verified" then return nil end
		local right = verifiedURL(row.result, row) or verifiedURL(row.existing, row)
		if verifiedURL(row.status, row) ~= right then return nil end
		return row.status
	end
	local function statement()
		local row, s = model(), stage()
		local info = verifiedStatus()
		if info then
			if info.prState == "merged" then return "Merged" end
			if info.prState == "closed" then return "Closed" end
			if info.prState == "open" then return "Open" end
			return "Status unknown"
		end
		if s == "checking" then return "Checking branches" end
		if s == "submitting" then return "Creating on GitHub" end
		if s == "error" then return "Creation not confirmed" end
		if s == "unavailable" then return "Creation unavailable" end
		if published() then return if row.status_error then "Status unknown" else "Pull request opened" end
		return if s == "ready" then "Ready to create" else ""
	end
	local function tone()
		local info, s = verifiedStatus(), stage()
		if info then
			if info.prState == "merged" then return purple end
			if info.prState == "open" then return green end
			if info.prState == "closed" then return amber end
			return muted
		end
		if s == "ready" and not model().status_error or s == "created" and not model().status_error then return green end
		if s == "unavailable" or s == "error" then return amber end
		return muted
	end
	local function prNumber()
		local row = model()
		local right = verifiedURL(row.result, row) or verifiedURL(row.existing, row)
		local number = if right then right:match("/pull/([1-9]%d*)$") else nil
		return if published() and number and #number <= 14 then "#" .. number else ""
	end

	local reveal = ui.use_state(nil :: number?)
	local generation, previous = 0, nil
	local timeline
	local function stopReveal()
		generation += 1
		if timeline then timeline:revert(); timeline = nil end
		reveal:set(nil)
	end
	ui.effect(function()
		local now = statement()
		local quiet = Motion.reduced()
		if quiet then stopReveal(); previous = now; return end
		if previous == now then return end
		previous = now
		stopReveal()
		if now == "" then return end
		reveal:set(0)
		local stamp = generation
		timeline = anime.createTimeline({ autoplay = false })
		for i = 1, frames do
			local f = i
			timeline:call(function()
				if generation == stamp then reveal:set(if f < frames then f else nil) end
			end, i * frameMs)
		end
		timeline:play()
	end)
	ui.on_cleanup(stopReveal)

	local function enter(delay)
		local running
		local function stop()
			if running then running:revert(); running = nil end
		end
		ui.effect(function() if Motion.reduced() then stop() end end)
		ui.on_cleanup(stop)
		return function(el)
			if not Motion.reduced_now() then
				stop()
				running = anime.animate(el, { y = { 4, 0 }, delay = delay, duration = 205, ease = "out(3)" })
			end
		end
	end

	local function detail(key)
		return function()
			local v = model()[key]
			return if optionalText(v, 260) then v else "Not yet verified"
		end
	end

	local function oid(value)
		return if type(value) == "string" and (#value == 40 or #value == 64) and string.match(value, "^%x+$")
			then string.lower(value) else nil
	end

	local function authorFields(value)
		local login = value.authorLogin
		if not optionalText(login, 100) or not string.match(login, "^[A-Za-z0-9%-%[%]_]+$") then return "", "" end
		local stamp = value.authorAt
		if type(stamp) ~= "number" or stamp < 1 or stamp >= 253402300800 or stamp ~= math.floor(stamp) then return login, login end
		if type(os) ~= "table" or type(os.date) ~= "function" or type(os.time) ~= "function" then return login, login end
		local ok, date = pcall(os.date, "!%Y-%m-%d", stamp)
		if not ok or type(date) ~= "string" then return login, login end
		local elapsed = os.time() - stamp
		local age = if elapsed < 0 then date elseif elapsed < 60 then "now"
			elseif elapsed < 3600 then tostring(math.floor(elapsed / 60)) .. "m"
			elseif elapsed < 86400 then tostring(math.floor(elapsed / 3600)) .. "h" else date
		return login .. " · " .. age, login .. " · " .. date
	end

	local function maybeHistory()
		local row = model()
		local commits = row.commits
		if type(commits) ~= "table" then return nil end
		local key = {}
		local head = oid(row.head_sha)
		local base = oid(row.base_sha)
		for idx = 1, math.min(#commits, 6) do
			local c = commits[idx]
			if type(c) == "table" and optionalText(c.title, 160) and optionalText(c.sha, 64)
				and #c.sha >= 7 and string.match(c.sha, "^%x+$") then
				local full = oid(c.oid)
				if full and string.sub(full, 1, 7) ~= string.lower(string.sub(c.sha, 1, 7)) then full = nil end
				local isHead = full and full == head
				local isBase = full and full == base
				local ref = if isHead then row.head elseif isBase then row.base else nil
				local lane = if isBase then "0" elseif isHead then "1" else ""
				local parents = {}
				if full and type(c.parentOids) == "table" then
					for pos = 1, math.min(#c.parentOids, 4) do
						local parent = oid(c.parentOids[pos])
						if parent then table.insert(parents, parent) end
					end
				end
				local author, fullAuthor = authorFields(c)
				table.insert(key, table.concat({ lane, string.sub(c.sha, 1, 7), c.title,
					if optionalText(ref, 260) then ref else "", full or "", table.concat(parents, ","),
					author, fullAuthor }, "\t"))
			end
		end
		return if #key > 0 then table.concat(key, "\n") else nil
	end

	local function history(key)
		local rows, byOid = {}, {}
		for _, line in ipairs(string.split(key, "\n")) do
			local values = string.split(line, "\t")
			local node = {
				lane = tonumber(values[1]), sha = values[2], title = values[3],
				ref = if values[4] ~= "" then values[4] else nil,
				oid = values[5], parents = string.split(values[6], ","),
				author = values[7], authorFull = values[8],
			}
			table.insert(rows, node)
			if node.oid ~= "" then
				byOid[node.oid] = if byOid[node.oid] == nil then #rows else false
			end
		end
		local edges, occupied = {}, {}
		for i, node in ipairs(rows) do
			for lane = 0, 2 do
				if occupied[lane] == i then occupied[lane] = nil end
			end
			node.lane = node.lane or 1
			local known = 0
			local seen = {}
			for _, parent in ipairs(node.parents) do
				local j = byOid[parent]
				if byOid[node.oid] == i and type(j) == "number" and j > i and not seen[j] then
					known += 1
					seen[j] = true
					local nextNode = rows[j]
					if nextNode.lane == nil then
						local choices = if known == 1 then { node.lane, 2, 0, 1 } else { 2, 0, 1 }
						for _, lane in ipairs(choices) do
							if not occupied[lane] then nextNode.lane = lane; break end
						end
						nextNode.lane = nextNode.lane or node.lane
					end
					if not occupied[nextNode.lane] then occupied[nextNode.lane] = j end
					table.insert(edges, { from = i, to = j })
				end
			end
		end
		local stack = { w_full = true, min_w = 0, gap = 0 }
		for i in ipairs(rows) do table.insert(stack, graphRow(rows, edges, i, compact, tone)) end
		return ui.column(stack)
	end

	local function heading()
		local row = model()
		return if optionalText(row.title, 256) then row.title else "Create pull request"
	end

	local function canRefresh()
		return published() and model().status_available == true and props.refresh ~= nil
	end
	local function about()
		local row, info = model(), verifiedStatus()
		if stage() == "error" or stage() == "unavailable" then
			return if optionalText(row.disabled_reason, 180) then row.disabled_reason
				elseif optionalText(row.error, 180) then row.error
				elseif stage() == "error" then "Check GitHub before trying again."
				else "An already-pushed branch is required."
		end
		if published() then
			if row.status_refreshing then return "Checking GitHub status" end
			if optionalText(row.status_error, 180) then return row.status_error end
			if info then
				if info.prState == "merged" then return "Merged into " .. (if optionalText(row.base, 260) then row.base else "the base branch") end
				if info.prState == "closed" then return "Closed on GitHub" end
				if info.prState == "open" and info.mergeability == "conflicting" then return "GitHub reports merge conflicts" end
				if info.prState == "open" and info.mergeability == "mergeable" then return "Mergeable on GitHub" end
			end
			return "GitHub confirmed this pull request."
		end
		if stage() == "submitting" then return "Waiting for GitHub to confirm" end
		if stage() == "checking" then return "Verifying the pushed branch" end
		return ""
	end
	local function checks()
		local info = verifiedStatus()
		if not info or type(info.ci) ~= "table" then return nil end
		local labels = { passed = "Checks passed", failed = "Checks failed", pending = "Checks pending",
			skipped = "Checks skipped", noChecks = "No checks reported" }
		return labels[info.ci.state]
	end
	local function checkLabel()
		local info = verifiedStatus()
		local label = checks()
		if not info or not label then return "" end
		local n = info.ci.totalCount
		if type(n) == "number" and n >= 1 and n <= 10000 and n == math.floor(n) then
			return label .. " · " .. tostring(n)
		end
		return label
	end
	local function checkTone()
		local info = verifiedStatus()
		if info and type(info.ci) == "table" then
			if info.ci.state == "passed" then return green end
			if info.ci.state == "failed" then return "$zeron.tone.danger.ink" end
			if info.ci.state == "pending" then return amber end
		end
		return muted
	end
	local function identity()
		return ui.row {
			w_full = true, min_w = 0, gap = "$space.1", wrap = true, items = "center",
			ui.show(function() return optionalText(model().repo, 260) end,
				small(detail("repo"), baseInk, { id = "native-pr-repository", min_w = 0, wrap = true })),
			ui.show(function() return optionalText(model().head, 260) and optionalText(model().base, 260) end,
				ui.row {
					min_w = 0, max_w = "100%", gap = "$space.1", wrap = true, items = "center",
					branchTag(detail("head"), true, "native-pr-head"),
					small("→", muted, { shrink = 0, aria_hidden = true }),
					branchTag(detail("base"), false, "native-pr-base"),
				}),
		}
	end

	return ui.column {
		id = "native-create-pull-request-surface",
		w_full = true, min_w = 0, gap = "$space.2",
		ui.show(function() return not visible() end, ui.row {
			w_full = true, justify = "end", wrap = true,
			createButton("native-create-pull-request",
				function() if stage() == "idle" and not model().disabled_reason then props.create() end end,
				function() return model().disabled_reason ~= nil end,
				function() return model().disabled_reason or "Review the pushed branch before creating a pull request." end),
		}),
		ui.show(visible, ui.column {
			id = "native-create-pull-request-card",
			w_full = true, min_w = 0, gap = "$space.1",
			bg = "$popover.bg", border = 1, border_color = "$border.subtle",
			rounded = ui.raw(15, "reference PR silhouette"),
			p = ui.raw(14, "reference PR card inner alignment"), on_mount = enter(0),
			on_resize = function(size)
				local narrow = size.w < 500
				if compact:peek() ~= narrow then compact:set(narrow) end
			end,
			ui.row {
				w_full = true, min_w = 0, gap = "$space.2", items = "start",
				ui.row {
					grow = 1, min_w = 0, gap = "$space.1", wrap = true, items = "center",
					ui.text {
						heading, literal = true, min_w = 0, wrap = true,
						text_size = ui.raw(14, "reference card title"), weight = "$font.weight.semibold", color = baseInk,
					},
					ui.show(function() return prNumber() ~= "" end, small(prNumber, muted, { shrink = 0 })),
				},
				ui.row {
					role = "status", label = statement, min_w = 0, shrink = 0, items = "center", gap = "$space.1",
					ui.div { w = 6, h = 6, rounded = "$radius.full", shrink = 0, bg = tone, aria_hidden = true },
					small(function() return M.scramble(statement(), reveal:get()) end, tone,
						{ font = "$font.mono", min_w = 0, wrap = false, aria_hidden = true }),
				},
			},
			ui.presence(maybeHistory, function(key)
				return ui.column { w_full = true, min_w = 0, on_mount = enter(55), history(key) }
			end),
			ui.show(function() return checks() ~= nil end, ui.row {
				w_full = true, items = "center", min_w = 0, gap = "$space.1", on_mount = enter(105),
				ui.row {
					rounded = "$radius.full", border = 1, border_color = "$border.subtle",
					items = "center", px = "$space.2", py = "$space.1",
					small(checkLabel, checkTone, { min_w = 0, wrap = true }),
				},
			}),
			ui.row {
				w_full = true, min_w = 0, gap = "$space.2", wrap = true, items = "end", justify = "between",
				pt = "$space.2",
				ui.column {
					w = function()
						if compact:get() or published() then return "100%" end
						return "55%"
					end,
					min_w = 0, gap = "$space.1",
					identity(),
					ui.show(function() return about() ~= "" end, small(about, tone, {
						id = "native-pr-outcome", min_w = 0, wrap = true,
					})),
				},
				ui.row {
					grow = 1, min_w = 0, gap = "$space.2", wrap = true, justify = "end", items = "center",
					ui.show(function() return stage() == "ready" and not canOpen() end,
						createButton("native-confirm-pull-request",
							function() if stage() == "ready" and not canOpen() then props.create() end end)),
					ui.show(canRefresh, Button {
						"Refresh status", id = "native-refresh-pull-request", tone = "ghost", size = "xs", shrink = 0,
						disabled = function() return model().status_refreshing == true end,
						on_click = function() if canRefresh() and not model().status_refreshing then props.refresh() end end,
					}),
					ui.show(published, createButton("native-view-pull-request",
						function() if published() then props.view() end end, nil, nil, "View pull request", true)),
					ui.show(function() return stage() ~= "submitting" end, Button {
						"Dismiss", tone = "ghost", size = "xs", shrink = 0,
						on_click = function() if stage() ~= "submitting" then props.dismiss() end end,
					}),
				},
			},
		}),
	}
end

return M.card
