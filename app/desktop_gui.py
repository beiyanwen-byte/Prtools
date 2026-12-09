#!/usr/bin/env python3
"""Tk desktop UI for local GitHub repositories and credential-helper auth."""

from __future__ import annotations

import fnmatch
from datetime import datetime, timezone
import queue
import re
import threading
from pathlib import Path
import webbrowser

try:
    import tkinter as tk
    from tkinter import filedialog, messagebox, simpledialog, ttk
except (ImportError, OSError):
    from environment_check import report_tk_startup_error
    report_tk_startup_error()
    raise SystemExit(1)

from desktop_backend import DesktopBackendError, default_workflow_name, uses_pom_tag_suggestion
from desktop_client import DesktopBackendClient
from environment_check import run_environment_check


WORKFLOW_ENVIRONMENTS = ((None, "全部 / All"), ("d1", "D1"), ("t1", "T1"))
WORKFLOW_STATUSES = ("仅成功 / Succeeded", "全部状态 / All statuses")
WORKFLOW_SELECT_RUN = "选择运行查看详情 / Select a run to view details"
WORKFLOW_NO_MATCH = "已加载记录无匹配 / No match in loaded records"
WORKFLOW_EMPTY = "没有可显示的 Tag 运行记录 / No matching tag runs"
WORKFLOW_JOB_FAILURES = ("failure", "cancelled", "timed_out", "action_required", "startup_failure")
WORKFLOW_JOB_TERMINAL = (*WORKFLOW_JOB_FAILURES, "success", "skipped", "neutral", "stale")
WORKFLOW_JOB_TIMESTAMP = re.compile(
    r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}"
    r"(?:\.[0-9]{1,6})?(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])"
)


class DesktopApp(tk.Tk):
    def __init__(self, backend=None):
        super().__init__()
        self.title("GitHub PR 小助手 · Desktop")
        self.geometry("1280x820")
        self.minsize(1120, 720)
        self.backend = backend or DesktopBackendClient()
        self.events = queue.Queue()
        self.busy = False
        self.repo_info = None
        self.remote_fresh = False
        self.tags_fresh = False
        self.tag_load_pending = False
        self.workflow_loaded = False
        self.workflow_load_pending = False
        self.workflow_has_more = False
        self.workflow_rows = []
        self.workflow_refreshed_at = ""
        self._workflow_visible_ids = set()
        self._workflow_environment_options = WORKFLOW_ENVIRONMENTS
        self._workflow_environment = None
        self._workflow_all_statuses = False
        self._workflow_snapshot_notices = ()
        self._workflow_load_error = False
        self._workflow_selected_index = None
        self._pending_workflow_approval_row = None
        self.comparison = None
        self.inspection = None
        self.file_items = []
        self.file_tree_files = {}
        self.source_commit_items = []
        self._commit_detail_cache = {}
        self._pending_commit_sha = None
        self.remote_branches = []
        self.remote_branch_shas = {}
        self.reviewers = []
        self.selected_reviewers = []
        self.verified_reviewers = set()
        self.special_reviewers = set()
        self.draft_context = None
        self.result_url = ""
        self._tag_resize_after_id = None
        self._tag_canvas_width = None
        self._environment_check_after_id = None
        self._commit_sash_initialized = False
        self._workflow_sash_initialized = False

        self.repo_path = tk.StringVar()
        self.origin_url = tk.StringVar()
        self.workspace_path = tk.StringVar()
        self.workspace_repositories = {}
        self.account = tk.StringVar(value="Not connected / 未连接")
        self.base = tk.StringVar()
        self.source = tk.StringVar()
        self.base_search = tk.StringVar()
        self.source_search = tk.StringVar()
        self.base_search_count = tk.StringVar(value="0")
        self.source_search_count = tk.StringVar(value="0")
        self.query = tk.StringVar()
        self.title_var = tk.StringVar()
        self.tag_branch_search = tk.StringVar()
        self.tag_suggestion_branches = set()
        self._tag_branch_default_active = True
        self.tag_search = tk.StringVar()
        self.tag_show_related = tk.BooleanVar(value=False)
        self.workflow_show_related = tk.BooleanVar(value=False)
        self.branch_tag_data = []
        self.tag_rows = {}
        self.status = tk.StringVar(value="选择本地 GitHub 仓库，然后连接 / Select a local GitHub repository")

        self.branch_suggestion_values = tk.StringVar()
        self.branch_suggestions = tk.Listbox(self, listvariable=self.branch_suggestion_values,
                                             exportselection=False, takefocus=False, activestyle="none")
        self.branch_suggestion_box = None
        self.branch_suggestions.bind("<Button-1>", self._click_branch_suggestion)
        self._build()
        for box, selected, entry in ((self.base_box, self.base, self.base_search),
                                     (self.source_box, self.source, self.source_search)):
            selected.trace_add("write", lambda *_args, selection=selected, text=entry: text.set(selection.get()))
            entry.trace_add("write", lambda *_args, widget=box: self._branch_input_changed(widget))
            box.configure(postcommand=self._hide_branch_suggestions)
            box.bind("<<ComboboxSelected>>", lambda event, selection=selected: self._accept_branch_input(event.widget, selection))
            box.bind("<Return>", lambda event, selection=selected: self._accept_branch_input(event.widget, selection))
            box.bind("<Escape>", lambda _event, selection=selected, text=entry: self._cancel_branch_input(selection, text))
            box.bind("<FocusOut>", self._hide_branch_suggestions)
            box.bind("<KeyRelease-BackSpace>", lambda event: self._show_branch_suggestions(event.widget))
            box.bind("<KeyRelease-Delete>", lambda event: self._show_branch_suggestions(event.widget))
            box.bind("<Down>", lambda event: self._move_branch_suggestion(event.widget, 1))
            box.bind("<Up>", lambda event: self._move_branch_suggestion(event.widget, -1))
        self._drain_after_id = self.after(80, self._drain_events)
        self._restore_after_id = self.after(120, self.restore_last_repository_path)
        self._environment_check_after_id = self.after(200, self._check_environment_once)
        self.protocol("WM_DELETE_WINDOW", self._close)

    def _build(self):
        self.style = ttk.Style(self)
        if "clam" in self.style.theme_names():
            self.style.theme_use("clam")
        self.style.configure("DeskTitle.TLabel", font=("Segoe UI", 18, "bold"), foreground="#172b4d")
        self.style.configure("DeskSubtitle.TLabel", font=("Segoe UI", 10), foreground="#57606a")
        self.style.configure("DeskStatus.TLabel", padding=(8, 5), background="#f1f5f9", foreground="#334155")
        self.style.configure("DeskCard.TLabelframe", padding=8)
        self.style.configure("DeskCard.TLabelframe.Label", font=("Segoe UI", 10, "bold"), foreground="#344054")
        self.style.configure("Desk.Treeview", rowheight=26, font=("Segoe UI", 9))
        self.style.configure("Desk.Treeview.Heading", font=("Segoe UI", 9, "bold"))
        self.style.configure("Accent.TButton", font=("Segoe UI", 9, "bold"), foreground="#ffffff",
                             background="#0969da", borderwidth=0, padding=(12, 6))
        self.style.map("Accent.TButton",
                       foreground=[("disabled", "#6e7781"), ("!disabled", "#ffffff")],
                       background=[("disabled", "#d0d7de"), ("active", "#0550ae"), ("!disabled", "#0969da")])
        outer = ttk.Frame(self, padding=10)
        outer.pack(fill="both", expand=True)
        outer.columnconfigure(0, weight=1)
        outer.rowconfigure(1, weight=1)
        workspace = ttk.LabelFrame(outer, text="工作文件夹 / Workspace", padding=8)
        workspace.grid(row=0, column=0, sticky="ew", pady=(0, 8))
        workspace.columnconfigure(0, weight=1)
        ttk.Entry(workspace, textvariable=self.workspace_path, state="readonly").grid(
            row=0, column=0, sticky="ew", padx=(0, 8))
        self.browse_button = ttk.Button(workspace, text="选择工作文件夹… / Browse…", command=self.browse)
        self.browse_button.grid(row=0, column=1)
        panes = ttk.Panedwindow(outer, orient="horizontal")
        panes.grid(row=1, column=0, sticky="nsew")
        sidebar = ttk.LabelFrame(panes, text="Git 仓库 / Repositories", padding=8, width=220)
        self.repo_sidebar = sidebar
        sidebar.configure(width=220)
        sidebar.rowconfigure(0, weight=1)
        sidebar.columnconfigure(0, weight=1)
        self.repo_tree = ttk.Treeview(sidebar, show="tree", selectmode="browse")
        self.repo_tree.grid(row=0, column=0, sticky="nsew")
        repo_scroll = ttk.Scrollbar(sidebar, orient="vertical", command=self.repo_tree.yview)
        repo_scroll.grid(row=0, column=1, sticky="ns")
        self.repo_tree.configure(yscrollcommand=repo_scroll.set)
        self.repo_tree.bind("<<TreeviewSelect>>", self._repository_selected)
        root = ttk.Frame(panes, padding=(12, 0, 0, 0))
        panes.add(sidebar, weight=0)
        panes.add(root, weight=1)
        root.columnconfigure(0, weight=1)
        root.rowconfigure(3, weight=1)

        ttk.Label(root, text="GitHub PR 小助手", style="DeskTitle.TLabel").grid(
            row=0, column=0, sticky="w")
        ttk.Label(root, textvariable=self.account).grid(row=0, column=1, sticky="e", padx=8)
        self.sign_out_button = ttk.Button(root, text="断开 / Sign out", command=self.sign_out, state="disabled")
        self.sign_out_button.grid(row=0, column=2, sticky="e")

        repo_frame = ttk.LabelFrame(root, text="当前仓库 / Selected repository", padding=8)
        repo_frame.grid(row=1, column=0, columnspan=3, sticky="ew", pady=(6, 4))
        repo_frame.columnconfigure(0, weight=1)
        ttk.Label(repo_frame, textvariable=self.repo_path).grid(row=0, column=0, sticky="ew", padx=(0, 6))
        self.connect_button = ttk.Button(repo_frame, text="重新连接 / Reconnect", command=self.connect)
        self.connect_button.grid(row=0, column=1, padx=(4, 0))
        self.token_button = ttk.Button(repo_frame, text="使用 Token… / Use token…", command=self._enter_token)
        self.token_button.grid(row=0, column=2, padx=(6, 0))
        self.origin_entry = ttk.Entry(repo_frame, textvariable=self.origin_url, state="readonly")
        self.origin_entry.grid(row=1, column=0, sticky="ew", padx=(0, 6))
        ttk.Label(repo_frame, text="远程地址 / Origin").grid(row=1, column=1, sticky="e")
        ttk.Button(repo_frame, text="连接诊断 / Help", command=self._show_connection_help).grid(
            row=1, column=2, sticky="ew", padx=(6, 0))

        branch_frame = ttk.LabelFrame(root, text="远程分支 / Remote branches", padding=8)
        branch_frame.grid(row=2, column=0, columnspan=3, sticky="ew", pady=6)
        branch_frame.columnconfigure(1, weight=1)
        branch_frame.columnconfigure(3, weight=1)
        ttk.Label(branch_frame, text="Base · 远程").grid(row=0, column=0, padx=(0, 5))
        self.base_box = ttk.Combobox(branch_frame, textvariable=self.base_search, state="disabled")
        self.base_box.grid(row=0, column=1, sticky="ew", padx=(0, 16))
        ttk.Label(branch_frame, text="Source · 远程").grid(row=0, column=2, padx=(0, 5))
        self.source_box = ttk.Combobox(branch_frame, textvariable=self.source_search, state="disabled")
        self.source_box.grid(row=0, column=3, sticky="ew", padx=(0, 8))
        self.compare_button = ttk.Button(branch_frame, text="比较 / Compare", command=self.compare, state="disabled")
        self.compare_button.grid(row=0, column=4)
        self.fetch_button = ttk.Button(branch_frame, text="Fetch origin / 同步远程", command=self.fetch_remote, state="disabled")
        self.fetch_button.grid(row=0, column=5, padx=(6, 0))
        ttk.Label(branch_frame, textvariable=self.base_search_count).grid(row=1, column=1, sticky="e", padx=(0, 16))
        ttk.Label(branch_frame, textvariable=self.source_search_count).grid(row=1, column=3, sticky="e", padx=(0, 8))
        ttk.Label(branch_frame, text="输入筛选 · Enter 确认 / Type to filter · Enter to select").grid(
            row=1, column=4, columnspan=2, sticky="e")

        notebook = ttk.Notebook(root)
        self.notebook = notebook
        notebook.grid(row=3, column=0, columnspan=3, sticky="nsew", pady=6)
        diff_tab = ttk.Frame(notebook, padding=8)
        pr_tab = ttk.Frame(notebook, padding=8)
        commits_tab = ttk.Frame(notebook, padding=8)
        activity_tab = ttk.Frame(notebook, padding=8)
        tags_tab = ttk.Frame(notebook, padding=8)
        workflow_tab = ttk.Frame(notebook, padding=8)
        self.tags_tab = tags_tab
        self.workflow_tab = workflow_tab
        notebook.add(workflow_tab, text="Workflow / 部署")
        notebook.add(tags_tab, text="Tags / 标签")
        notebook.add(diff_tab, text="代码差异 / Changes")
        notebook.add(pr_tab, text="PR 与审核人 / PR & Reviewers")
        notebook.add(commits_tab, text="Source 提交记录 / Source Commits")
        notebook.add(activity_tab, text="运行日志 / Activity")
        notebook.bind("<<NotebookTabChanged>>", self._notebook_tab_changed)

        tags_tab.columnconfigure(0, weight=1)
        tags_tab.rowconfigure(1, weight=1)
        tag_controls = ttk.Frame(tags_tab)
        tag_controls.grid(row=0, column=0, sticky="ew", pady=(0, 8))
        tag_controls.columnconfigure(1, weight=1)
        tag_controls.columnconfigure(3, weight=1)
        ttk.Label(tag_controls, text="Branch 筛选").grid(row=0, column=0, padx=(0, 6))
        self.tag_branch_search_entry = ttk.Entry(tag_controls, textvariable=self.tag_branch_search, state="disabled")
        self.tag_branch_search_entry.grid(row=0, column=1, sticky="ew", padx=(0, 12))
        ttk.Label(tag_controls, text="搜索 Tag").grid(row=0, column=2, padx=(0, 6))
        self.tag_search_entry = ttk.Entry(tag_controls, textvariable=self.tag_search, state="disabled")
        self.tag_search_entry.grid(row=0, column=3, sticky="ew")
        self.tag_refresh_button = ttk.Button(tag_controls, text="刷新 / Refresh", command=self.refresh_tags, state="disabled")
        self.tag_refresh_button.grid(row=0, column=4, padx=(6, 0))
        self.tag_related_checkbox = ttk.Checkbutton(
            tag_controls, text="显示其他关联分支 / Show other reachable branches",
            variable=self.tag_show_related, command=self._render_branch_tags, state="disabled")
        self.tag_related_checkbox.grid(row=1, column=0, columnspan=4, sticky="w", pady=(6, 0))
        self.tag_branch_search.trace_add("write", self._tag_branch_filter_changed)
        self.tag_search.trace_add("write", self._tag_filter_changed)
        tag_table = ttk.Frame(tags_tab)
        tag_table.grid(row=1, column=0, columnspan=2, sticky="nsew")
        tag_table.columnconfigure(0, weight=1)
        tag_table.rowconfigure(1, weight=1)
        self.tag_header = tk.Canvas(tag_table, height=28, highlightthickness=0, background="#f2f5f8")
        self.tag_header.grid(row=0, column=0, sticky="ew")
        self.tag_list = tk.Canvas(tag_table, highlightthickness=0, background="white", takefocus=True)
        self.tag_list.grid(row=1, column=0, sticky="nsew")
        tag_scroll = ttk.Scrollbar(tag_table, orient="vertical", command=self.tag_list.yview)
        tag_scroll.grid(row=1, column=1, sticky="ns")
        self.tag_list.configure(yscrollcommand=tag_scroll.set)
        self.tag_list.bind("<Configure>", self._tag_list_resized)
        self.tag_list.bind("<Button-1>", self._tag_list_click)
        self.tag_list.bind("<MouseWheel>", self._tag_list_mousewheel)
        self.tag_list.bind("<Button-4>", lambda _event: self.tag_list.yview_scroll(-3, "units"))
        self.tag_list.bind("<Button-5>", lambda _event: self.tag_list.yview_scroll(3, "units"))
        self.tag_result = ttk.Label(tags_tab, text="", wraplength=800)
        self.tag_result.grid(row=2, column=0, sticky="ew", pady=(6, 0))

        workflow_tab.columnconfigure(0, weight=1)
        # Keep space for the tree headings, three rows, and its scrollbar.
        workflow_tab.rowconfigure(1, weight=1, minsize=112)
        workflow_header = ttk.Frame(workflow_tab)
        workflow_header.grid(row=0, column=0, sticky="ew", pady=(0, 6))
        workflow_header.columnconfigure(0, weight=1)
        self.workflow_name = tk.StringVar(value="")
        ttk.Label(workflow_header, text="Workflow · 只读 / Read only").grid(row=0, column=0, sticky="w")
        self.workflow_name_entry = ttk.Entry(workflow_header, textvariable=self.workflow_name, width=28, state="readonly")
        self.workflow_name_entry.grid(row=0, column=1, padx=(6, 0))
        self.workflow_refresh_button = ttk.Button(workflow_header, text="刷新 / Refresh",
                                                  command=lambda: self.load_workflow_tags(reset=True))
        self.workflow_refresh_button.grid(row=0, column=2, padx=(6, 0))
        self.workflow_more_button = ttk.Button(workflow_header, text="加载更多 / Load more",
                                               command=lambda: self.load_workflow_tags(reset=False))
        self.workflow_more_button.grid(row=0, column=3, padx=(6, 0))
        workflow_filters = ttk.Frame(workflow_header)
        workflow_filters.grid(row=1, column=0, columnspan=4, sticky="w", pady=(6, 0))
        ttk.Label(workflow_filters, text="环境 / Env").pack(side="left")
        self.workflow_environment_box = ttk.Combobox(workflow_filters, width=24, state="readonly",
                                                     values=[label for _, label in WORKFLOW_ENVIRONMENTS])
        self.workflow_environment_box.current(0)
        self.workflow_environment_box.pack(side="left", padx=(4, 12))
        ttk.Label(workflow_filters, text="状态 / Status").pack(side="left")
        self.workflow_status_box = ttk.Combobox(workflow_filters, width=18, state="readonly", values=WORKFLOW_STATUSES)
        self.workflow_status_box.current(0)
        self.workflow_status_box.pack(side="left", padx=(4, 0))
        self.workflow_environment_box.bind("<<ComboboxSelected>>", self._workflow_environment_changed)
        self.workflow_status_box.bind("<<ComboboxSelected>>", self._workflow_status_changed)
        workflow_panes = ttk.Panedwindow(workflow_tab, orient="horizontal")
        workflow_panes.grid(row=1, column=0, sticky="nsew")
        self.workflow_panes = workflow_panes
        workflow_list_frame = ttk.Frame(workflow_panes, padding=(0, 0, 8, 0))
        workflow_panes.add(workflow_list_frame, weight=3)
        workflow_panes.bind("<Map>", self._initialize_workflow_sash, add="+")
        workflow_list_frame.rowconfigure(0, weight=1)
        workflow_list_frame.columnconfigure(0, weight=1)
        self.workflow_list = ttk.Treeview(
            workflow_list_frame, columns=("state", "environment", "time", "run"),
            selectmode="browse", style="Desk.Treeview")
        self.workflow_list.heading("#0", text="Tag / ref")
        self.workflow_list.column("#0", width=110, minwidth=90, stretch=True)
        for column, title, width in (
                ("state", "状态 / Status", 130), ("environment", "Env / 部署", 110),
                ("time", "创建时间 / Created", 155), ("run", "Run", 75)):
            self.workflow_list.heading(column, text=title)
            self.workflow_list.column(column, width=width, minwidth=100 if column == "environment" else width,
                                      stretch=column == "environment")
        self.workflow_list.grid(row=0, column=0, sticky="nsew")
        workflow_scroll = ttk.Scrollbar(workflow_list_frame, orient="vertical", command=self.workflow_list.yview)
        workflow_scroll.grid(row=0, column=1, sticky="ns")
        workflow_xscroll = ttk.Scrollbar(workflow_list_frame, orient="horizontal", command=self.workflow_list.xview)
        workflow_xscroll.grid(row=1, column=0, sticky="ew")
        self.workflow_list.configure(yscrollcommand=workflow_scroll.set, xscrollcommand=workflow_xscroll.set)
        self.workflow_list.tag_configure("has_failures", foreground="#b42318")
        self.workflow_list.bind("<<TreeviewSelect>>", self._workflow_selected)
        # Native selection first, then authorize only from direct list input;
        # deferred <<TreeviewSelect>> events are render-only.
        intent_tag = "WorkflowApprovalIntent"
        widget, tree_class, *other_tags = self.workflow_list.bindtags()
        self.workflow_list.bindtags((widget, tree_class, intent_tag, *other_tags))
        self.workflow_list.bind_class(intent_tag, "<Button-1>", self._workflow_mouse_selected)
        for key in ("Up", "Down", "space", "Return"):
            self.workflow_list.bind_class(intent_tag, f"<KeyPress-{key}>", self._workflow_key_selected)
        workflow_detail = ttk.LabelFrame(workflow_panes, text="运行详情 / Run details", padding=8)
        workflow_panes.add(workflow_detail, weight=2)
        workflow_detail.rowconfigure(0, weight=1)
        workflow_detail.columnconfigure(0, weight=1)
        self.workflow_detail_canvas = tk.Canvas(workflow_detail, highlightthickness=0, background="#f2f5f8")
        self.workflow_detail_canvas.grid(row=0, column=0, sticky="nsew")
        self.workflow_detail_scrollbar = ttk.Scrollbar(
            workflow_detail, orient="vertical", command=self.workflow_detail_canvas.yview)
        self.workflow_detail_scrollbar.grid(row=0, column=1, sticky="ns")
        self.workflow_detail_canvas.configure(yscrollcommand=self.workflow_detail_scrollbar.set)
        self._workflow_detail_content = ttk.Frame(self.workflow_detail_canvas, padding=(4, 4, 12, 4))
        self._workflow_detail_content.columnconfigure(0, weight=1)
        self._workflow_detail_window = self.workflow_detail_canvas.create_window(
            (0, 0), window=self._workflow_detail_content, anchor="nw")
        self._workflow_detail_labels = []
        self._workflow_detail_wraplength = 800
        self._workflow_detail_content.bind("<Configure>", self._workflow_detail_content_configured)
        self.workflow_detail_canvas.bind("<Configure>", self._workflow_detail_canvas_configured)
        self.workflow_detail_canvas.bind("<MouseWheel>", self._workflow_detail_mousewheel)
        self.workflow_detail_canvas.bind("<Button-4>", lambda _event: self.workflow_detail_canvas.yview_scroll(-3, "units"))
        self.workflow_detail_canvas.bind("<Button-5>", lambda _event: self.workflow_detail_canvas.yview_scroll(3, "units"))
        workflow_actions = ttk.Frame(workflow_detail)
        workflow_actions.grid(row=1, column=0, columnspan=2, sticky="ew", pady=(6, 0))
        workflow_actions.columnconfigure(0, weight=1)
        self.workflow_related_checkbox = ttk.Checkbutton(
            workflow_actions, text="显示其他关联分支 / Show other reachable branches",
            variable=self.workflow_show_related, command=self._workflow_selected)
        self.workflow_related_checkbox.grid(row=0, column=0, sticky="w")
        self.workflow_open_button = ttk.Button(workflow_actions, text="在 GitHub 查看 / Open on GitHub",
                                               command=self._open_workflow_run)
        self.workflow_open_button.grid(row=0, column=1, sticky="e")
        self._set_workflow_detail_message(WORKFLOW_SELECT_RUN)
        workflow_footer = ttk.Frame(workflow_tab)
        workflow_footer.grid(row=2, column=0, sticky="ew", pady=(6, 0))
        workflow_footer.columnconfigure(0, weight=1)
        footer_canvas = tk.Canvas(workflow_footer, height=1, width=1, highlightthickness=0, borderwidth=0)
        footer_canvas.grid(row=0, column=0, sticky="ew")
        footer_scroll = ttk.Scrollbar(workflow_footer, orient="vertical", command=footer_canvas.yview)
        footer_scroll.grid(row=0, column=1, sticky="ns")
        footer_canvas.configure(yscrollcommand=footer_scroll.set)
        self.workflow_result = ttk.Label(footer_canvas, text="打开页面时加载 / Loaded when opened", justify="left")
        # Keep the footer's requested height independent of wrapped notices.
        # Longer messages remain readable via the footer scrollbar.
        footer_canvas.configure(height=4 * self.workflow_result.winfo_reqheight())
        footer_window = footer_canvas.create_window(0, 0, anchor="nw", window=self.workflow_result)

        def resize_workflow_footer(event):
            footer_canvas.itemconfigure(footer_window, width=event.width)
            self.workflow_result.configure(wraplength=max(1, event.width))

        footer_canvas.bind("<Configure>", resize_workflow_footer)
        self.workflow_result.bind("<Configure>", lambda _event: footer_canvas.configure(scrollregion=footer_canvas.bbox("all")))

        commits_tab.columnconfigure(0, weight=1)
        commits_tab.rowconfigure(1, weight=1)
        self.commit_summary = tk.StringVar(value="Fetch origin and compare remote branches to view source history.")
        ttk.Label(commits_tab, textvariable=self.commit_summary, wraplength=800).grid(
            row=0, column=0, sticky="ew", pady=(0, 6))
        commit_panes = ttk.Panedwindow(commits_tab, orient="vertical")
        commit_panes.grid(row=1, column=0, sticky="nsew")
        commit_list_frame = ttk.Frame(commit_panes)
        commit_list_frame.rowconfigure(0, weight=1)
        commit_list_frame.columnconfigure(0, weight=1)
        self.commit_list = ttk.Treeview(commit_list_frame, columns=("date", "author", "subject"),
                                        selectmode="browse")
        self.commit_list.heading("#0", text="Commit")
        self.commit_list.heading("date", text="作者时间 / Author time")
        self.commit_list.heading("author", text="作者 / Author")
        self.commit_list.heading("subject", text="提交标题 / Subject")
        self.commit_list.column("#0", width=90, stretch=False)
        self.commit_list.column("date", width=190, stretch=False)
        self.commit_list.column("author", width=150, stretch=False)
        self.commit_list.column("subject", width=420)
        self.commit_list.grid(row=0, column=0, sticky="nsew")
        commit_scroll = ttk.Scrollbar(commit_list_frame, orient="vertical", command=self.commit_list.yview)
        commit_scroll.grid(row=0, column=1, sticky="ns")
        self.commit_list.configure(yscrollcommand=commit_scroll.set)
        self.commit_list.bind("<<TreeviewSelect>>", self._commit_selected)
        commit_detail_frame = ttk.LabelFrame(commit_panes, text="提交详情 / Commit details")
        commit_detail_frame.rowconfigure(0, weight=1)
        commit_detail_frame.columnconfigure(0, weight=1)
        self.commit_view = tk.Text(commit_detail_frame, wrap="word", font=("Consolas", 10), state="disabled")
        self.commit_view.grid(row=0, column=0, sticky="nsew")
        detail_scroll = ttk.Scrollbar(commit_detail_frame, orient="vertical", command=self.commit_view.yview)
        detail_scroll.grid(row=0, column=1, sticky="ns")
        self.commit_view.configure(yscrollcommand=detail_scroll.set)
        commit_panes.add(commit_list_frame, weight=3)
        commit_panes.add(commit_detail_frame, weight=2)
        self.commit_panes = commit_panes
        commit_panes.bind("<Map>", self._initialize_commit_sash, add="+")

        activity_header = ttk.Frame(activity_tab)
        activity_header.pack(fill="x", pady=(0, 6))
        ttk.Label(activity_header, text="本次运行记录（不含 token、远程 URL 或本地路径） / Current session log (redacted)").pack(side="left")
        self.refresh_activity_button = ttk.Button(activity_header, text="刷新 / Refresh", command=self.refresh_activity)
        self.refresh_activity_button.pack(side="right")
        activity_content = ttk.Frame(activity_tab)
        activity_content.pack(fill="both", expand=True)
        activity_content.rowconfigure(0, weight=1)
        activity_content.columnconfigure(0, weight=1)
        self.activity_view = ttk.Treeview(
            activity_content, columns=("time", "stage", "outcome", "detail"),
            show="headings", style="Desk.Treeview")
        for column, title, width in (("time", "时间 / Time", 110), ("stage", "操作 / Operation", 180),
                                     ("outcome", "结果 / Result", 100), ("detail", "详情 / Details", 520)):
            self.activity_view.heading(column, text=title)
            self.activity_view.column(column, width=width, stretch=column == "detail", anchor="w")
        self.activity_view.grid(row=0, column=0, sticky="nsew")
        activity_scroll = ttk.Scrollbar(activity_content, orient="vertical", command=self.activity_view.yview)
        activity_scroll.grid(row=0, column=1, sticky="ns")
        activity_horizontal = ttk.Scrollbar(activity_content, orient="horizontal", command=self.activity_view.xview)
        activity_horizontal.grid(row=1, column=0, sticky="ew")
        self.activity_view.configure(yscrollcommand=activity_scroll.set, xscrollcommand=activity_horizontal.set)
        self.activity_view.tag_configure("ok", foreground="#18794e")
        self.activity_view.tag_configure("warning", foreground="#8a5a00")
        self.activity_view.tag_configure("error", foreground="#b42318")
        self.activity_view.tag_configure("started", foreground="#57606a")
        self.activity_view.tag_configure("skipped", foreground="#6e7781")

        diff_tab.columnconfigure(0, weight=1)
        diff_tab.rowconfigure(1, weight=1)
        self.summary = tk.StringVar(value="选择远程分支并比较 / Select remote branches and compare")
        summary_card = ttk.LabelFrame(diff_tab, text="比较摘要 / Comparison summary", style="DeskCard.TLabelframe")
        summary_card.grid(row=0, column=0, sticky="ew", pady=(0, 8))
        summary_card.columnconfigure(0, weight=1)
        ttk.Label(summary_card, textvariable=self.summary, style="DeskSubtitle.TLabel",
                  wraplength=900, justify="left").grid(row=0, column=0, sticky="ew")
        panes = ttk.Panedwindow(diff_tab, orient="horizontal")
        panes.grid(row=1, column=0, sticky="nsew")
        left, right = ttk.Frame(panes), ttk.Frame(panes)
        panes.add(left, weight=1)
        panes.add(right, weight=3)
        left.rowconfigure(0, weight=1)
        left.columnconfigure(0, weight=1)
        self.files = ttk.Treeview(left, columns=("count", "add", "delete"), selectmode="browse")
        self.files.heading("#0", text="变更文件 / Changed files")
        self.files.column("#0", width=260)
        self.files.heading("count", text="文件数")
        self.files.column("count", width=65, anchor="e", stretch=False)
        self.files.heading("add", text="+")
        self.files.heading("delete", text="−")
        self.files.column("add", width=55, anchor="e", stretch=False)
        self.files.column("delete", width=55, anchor="e", stretch=False)
        self.files.grid(row=0, column=0, sticky="nsew")
        file_scroll = ttk.Scrollbar(left, orient="vertical", command=self.files.yview)
        file_scroll.grid(row=0, column=1, sticky="ns")
        file_horizontal = ttk.Scrollbar(left, orient="horizontal", command=self.files.xview)
        file_horizontal.grid(row=1, column=0, sticky="ew")
        self.files.configure(yscrollcommand=file_scroll.set, xscrollcommand=file_horizontal.set)
        self.files.bind("<<TreeviewSelect>>", self.show_file)
        right.rowconfigure(0, weight=1)
        right.columnconfigure(0, weight=1)
        self.patch = tk.Text(right, wrap="none", font=("Consolas", 10), state="disabled")
        self.patch.grid(row=0, column=0, sticky="nsew")
        patch_scroll = ttk.Scrollbar(right, orient="vertical", command=self.patch.yview)
        patch_scroll.grid(row=0, column=1, sticky="ns")
        self.patch.configure(yscrollcommand=patch_scroll.set)
        self.patch.tag_configure("add", foreground="#116329", background="#e6ffec")
        self.patch.tag_configure("del", foreground="#82071e", background="#ffebe9")
        self.patch.tag_configure("hunk", foreground="#0550ae", background="#ddf4ff")

        pr_tab.columnconfigure(0, weight=1)
        pr_tab.rowconfigure(0, weight=1)
        pr_scroll_frame = ttk.Frame(pr_tab)
        pr_scroll_frame.grid(row=0, column=0, sticky="nsew")
        pr_scroll_frame.columnconfigure(0, weight=1)
        pr_scroll_frame.rowconfigure(0, weight=1)
        self.pr_canvas = tk.Canvas(pr_scroll_frame, highlightthickness=0, background="#f2f5f8")
        self.pr_canvas.grid(row=0, column=0, sticky="nsew")
        pr_scroll = ttk.Scrollbar(pr_scroll_frame, orient="vertical", command=self.pr_canvas.yview)
        pr_scroll.grid(row=0, column=1, sticky="ns")
        self.pr_canvas.configure(yscrollcommand=pr_scroll.set)
        self.pr_content = ttk.Frame(self.pr_canvas, padding=4)
        self.pr_content.columnconfigure(1, weight=1)
        self._pr_canvas_window = self.pr_canvas.create_window((0, 0), window=self.pr_content, anchor="nw")
        self.pr_content.bind("<Configure>", self._pr_content_configured)
        self.pr_canvas.bind("<Configure>", self._pr_canvas_configured)
        self.pr_canvas.bind("<MouseWheel>", self._pr_mousewheel)
        self.pr_canvas.bind("<Button-4>", lambda _event: self.pr_canvas.yview_scroll(-3, "units"))
        self.pr_canvas.bind("<Button-5>", lambda _event: self.pr_canvas.yview_scroll(3, "units"))
        ttk.Label(self.pr_content, text="标题 / Title").grid(row=0, column=0, sticky="nw", padx=(0, 8), pady=4)
        ttk.Entry(self.pr_content, textvariable=self.title_var).grid(row=0, column=1, columnspan=3, sticky="ew", pady=4)
        ttk.Label(self.pr_content, text="正文 / Description").grid(row=1, column=0, sticky="nw", padx=(0, 8), pady=4)
        self.body = tk.Text(self.pr_content, height=8, wrap="word")
        self.body.grid(row=1, column=1, columnspan=3, sticky="ew", pady=4)
        reviewer_frame = ttk.LabelFrame(self.pr_content, text="仓库可分配审核人 / Assignable reviewers", padding=8)
        reviewer_frame.grid(row=2, column=0, columnspan=4, sticky="ew", pady=8)
        reviewer_frame.columnconfigure(0, weight=1)
        reviewer_frame.columnconfigure(2, weight=1)
        ttk.Entry(reviewer_frame, textvariable=self.query).grid(row=0, column=0, sticky="ew", padx=(0, 5))
        self.reviewer_search_button = ttk.Button(
            reviewer_frame, text="搜索 / Search", command=self.search_reviewers, state="disabled")
        self.reviewer_search_button.grid(row=0, column=1, padx=4)
        self.reviewer_results = tk.Listbox(reviewer_frame, height=5, exportselection=False)
        self.reviewer_results.grid(row=1, column=0, sticky="ew", pady=5)
        self.reviewer_add_button = ttk.Button(
            reviewer_frame, text="添加 → / Add", command=self.add_reviewer, state="disabled")
        self.reviewer_add_button.grid(row=1, column=1, padx=5)
        self.reviewer_selected = tk.Listbox(reviewer_frame, height=5, exportselection=False)
        self.reviewer_selected.grid(row=1, column=2, sticky="ew", pady=5)
        self.reviewer_remove_button = ttk.Button(
            reviewer_frame, text="移除 / Remove", command=self.remove_reviewer, state="disabled")
        self.reviewer_remove_button.grid(row=1, column=3, padx=5)

        action_row = ttk.Frame(self.pr_content)
        action_row.grid(row=4, column=0, columnspan=4, sticky="ew", pady=(4, 0))
        action_row.columnconfigure(0, weight=1)
        self.save_button = ttk.Button(action_row, text="保存设置 / Save", command=self.save_settings, state="disabled")
        self.save_button.grid(row=0, column=1, padx=4)
        self.inspect_button = ttk.Button(action_row, text="检查已有 PR / Inspect", command=self.inspect, state="disabled")
        self.inspect_button.grid(row=0, column=2, padx=4)
        self.create_button = ttk.Button(action_row, text="核对并创建 / Review & Create", command=self.confirm_create,
                                        state="disabled", style="Accent.TButton")
        self.create_button.grid(row=0, column=3, padx=(4, 0))
        self.create_hint = ttk.Label(action_row, text="", wraplength=800)
        self.create_hint.grid(row=1, column=0, columnspan=4, sticky="w", padx=4, pady=(3, 0))

        self.pr_result = ttk.Label(self.pr_content, text="", wraplength=800)
        self.pr_result.grid(row=5, column=0, columnspan=4, sticky="w", pady=5)
        self.pr_link = ttk.Label(self.pr_content, text="", foreground="#0969da", cursor="hand2")
        self.pr_link.grid(row=6, column=0, columnspan=4, sticky="w")
        self.pr_link.bind("<Button-1>", lambda _event: webbrowser.open(self.result_url) if self.result_url else None)

        ttk.Label(root, textvariable=self.status, wraplength=900).grid(
            row=4, column=0, columnspan=3, sticky="ew", pady=(7, 0))
        self._update_controls()

    @staticmethod
    def _find_workspace_repositories(path):
        root = Path(path)
        if not root.is_dir():
            raise DesktopBackendError("workspace_unavailable", "工作文件夹不可用 / Workspace folder is unavailable.")
        try:
            children = sorted((p for p in root.iterdir() if p.is_dir() and not p.is_symlink()),
                              key=lambda p: p.name.casefold())
            return [(str(p), p.name) for p in [root, *children] if (p / ".git").exists()]
        except OSError:
            raise DesktopBackendError("workspace_unavailable", "无法读取工作文件夹 / Cannot read workspace folder.") from None

    def browse(self):
        selected = filedialog.askdirectory(parent=self, mustexist=True)
        if selected:
            self._select_workspace(selected, remember=True)

    def _select_workspace(self, path, *, remember=False):
        self._clear_repository_state()
        self.workspace_path.set(path)
        self.workspace_repositories.clear()
        self.repo_tree.delete(*self.repo_tree.get_children())

        def work():
            repositories = self._find_workspace_repositories(path)
            if remember:
                self.backend.remember_local_repository_path(path)
            return repositories

        self._run_async("查找 Git 仓库… / Finding Git repositories…", work, self._workspace_loaded)

    def _workspace_loaded(self, repositories):
        root = self.repo_tree.insert("", "end", text=self.workspace_path.get(), open=True)
        for path, name in repositories:
            iid = self.repo_tree.insert(root, "end", text=name)
            self.workspace_repositories[iid] = path
        self.status.set(f"找到 {len(repositories)} 个 Git 仓库；请选择仓库 / Select a repository")

    def _repository_selected(self, _event=None):
        selection = self.repo_tree.selection()
        path = self.workspace_repositories.get(selection[0]) if selection else None
        if self.busy:
            return
        if not path:
            self._clear_repository_state()
            self.status.set("请选择一个 Git 仓库 / Select a Git repository")
            return
        self._clear_repository_state()
        self.repo_path.set(path)
        self.connect()

    def _check_environment_once(self):
        self._environment_check_after_id = None
        result = run_environment_check()
        if result["ok"]:
            return
        details = "\n".join(
            f"- {item['message']}\n  {item['hint']}" for item in result["failures"])
        messagebox.showwarning(
            "启动环境检查 / Environment check",
            "发现启动依赖问题，请按提示安装或修复：\n" + details,
            parent=self,
        )
        self.status.set("启动环境检查未通过；请按提示修复后重试 / Environment check failed")

    def restore_last_repository_path(self):
        if self.busy or self.workspace_path.get().strip():
            return

        def loaded(result):
            draft = result.get("draft", {}) if isinstance(result, dict) else {}
            path = draft.get("local_repository_path") if isinstance(draft, dict) else None
            if isinstance(path, str) and path:
                self._select_workspace(path)

        self._run_async("读取上次选择的目录… / Restoring last selected directory…",
                        self.backend.load_settings, loaded)

    def connect(self, *, token=None):
        path = self.repo_path.get().strip()
        if not path:
            self.status.set("先选择本地仓库文件夹 / Choose a local repository folder first")
            return

        origin_url = ""

        def work():
            nonlocal origin_url
            try:
                description = self.backend.describe_repository(path)
                origin_url = description.get("origin_url", "")
                if token is not None:
                    identity = description["repository"]
                    info = self.backend.connect_repository(path, token=token, expected_repository=identity)
                    try:
                        self.backend.save_repository_credential()
                    except DesktopBackendError as error:
                        if error.code != "credential_store_unavailable":
                            raise
                        info["credential_storage_warning"] = True
                        info["credential_storage_hint"] = error.message
                else:
                    helper_error = None
                    try:
                        info = self.backend.connect_repository(path)
                        identity = info["repository"]
                    except DesktopBackendError as error:
                        if error.code not in ("credential_missing", "credential_helper_timeout", "credential_helper_unavailable",
                                              "github_auth_failed", "github_access_denied", "github_sso_required"):
                            raise
                        helper_error = error
                        identity = description["repository"]
                    try:
                        saved_info = self.backend.connect_saved_repository(path, expected_repository=identity)
                        storage_unavailable = False
                    except DesktopBackendError as error:
                        if error.code != "credential_store_unavailable":
                            raise
                        saved_info = None
                        storage_unavailable = True
                    if saved_info:
                        # The worker reads the repository credential in the
                        # repository's execution environment, never the GUI OS.
                        info = saved_info
                    elif helper_error:
                        raise helper_error
                    elif storage_unavailable:
                        info["credential_read_warning"] = True
                fetch_error = ""
                try:
                    fetch = self.backend.fetch_remote()
                except DesktopBackendError as error:
                    fetch = None
                    fetch_error = error.message
                branches = self.backend.load_branches()
                settings = self.backend.load_settings()
                return ({**info, "origin_url": origin_url}, branches, settings.get("draft", {}), fetch, fetch_error,
                        settings.get("branch_selection"), settings.get("reviewer_selection"),
                        settings.get("tag_rules", {}))
            except Exception:
                self.backend.sign_out()
                raise

        def failed(error):
            self.origin_url.set(origin_url)
            self._connect_failed(error, manual_token=token is not None)

        self._run_async("读取本地 origin、Git 凭据和远程分支… / Connecting and loading remote branches…", work,
                        self._connected, on_error=failed)

    def _connect_failed(self, error, *, manual_token=False):
        if manual_token or error.code not in ("credential_missing", "credential_invalid", "github_auth_failed"):
            self.status.set(f"{error.message} · 见连接诊断 / See Connection Help")
            return
        self.status.set("Git 凭据无效或缺失，请输入另一账号的 PAT（不会覆盖无关仓库凭据） / Enter this repository's PAT")
        self._enter_token()

    def _show_connection_help(self):
        messagebox.showinfo(
            "连接诊断 / Connection Help",
            "1. 在该仓库所在的 Windows 或 WSL 终端运行 git remote get-url origin，核对地址。\n"
            "   Run git remote get-url origin in the repository’s Windows or WSL terminal.\n"
            "   显式 ssh.github.com:443 或 SSH 主机别名不受支持；请用标准 GitHub.com origin。\n"
            "   For SSH on port 443, keep a standard GitHub.com origin and configure the SSH client.\n\n"
            "2. Token 连接失败：检查有效期、目标仓库授权和组织审批/SSO。\n"
            "   PAT rejected: check expiry, repository access and organization approval/SSO.\n\n"
            "3. 已连接但 Fetch 失败：未手输或保存 PAT 时，SSH origin 使用 Git 的 SSH 配置。\n"
            "   用 git ls-remote origin HEAD 检查读取权限；SSH 可另用 ssh -T git@github.com。\n"
            "   A manual or app-saved PAT uses HTTPS for standard GitHub SSH origins; check HTTPS access on port 443.\n"
            "   手输或应用保存的 PAT 会对标准 GitHub SSH origin 改走 HTTPS，检查 443 端口是否可达。\n\n"
            "详细排查见 docs/操作说明.md / See docs/操作说明.md for details.",
            parent=self,
        )

    def _enter_token(self):
        if not self.repo_path.get().strip() or self.busy:
            return
        token = simpledialog.askstring(
            "GitHub PAT", "请输入此仓库使用的 GitHub PAT：\n"
            "用户名由 PAT 验证的账号提供；PAT 填在密码位置。验证成功后按仓库保存，不覆盖另一个仓库。", show="*", parent=self)
        if token:
            self.connect(token=token.strip())

    def _apply_tag_rules(self, tag_rules, repository=""):
        name = repository.rsplit("/", 1)[-1].casefold()
        default_filter = ("env_d1_2b4" if name in ("example-common-model", "example-common-lib")
                          else tag_rules.get("branch_filter", "env-d*"))
        self.tag_branch_search.set(default_filter)
        self._tag_branch_default_active = True
        self.tag_suggestion_branches = {rule["branch"] for rule in tag_rules.get("suggestions", [])}

    def _connected(self, result):
        info, branches, draft, _fetch, fetch_error, branch_selection, reviewer_selection, tag_rules = result
        self.origin_url.set(info.get("origin_url", ""))
        self.tag_load_pending = False
        self._apply_tag_rules(tag_rules, info["repository"])
        names = [item["name"] for item in branches]
        self.remote_branches = names
        self.remote_branch_shas = {item["name"]: item["sha"] for item in branches}
        self.repo_info = info
        self.workflow_name.set(default_workflow_name(info["repository"]))
        self.remote_fresh = not bool(fetch_error)
        self.tags_fresh = bool(_fetch and _fetch.get("tags_fresh"))
        self._filter_branch_options()
        repo_key = info["repository"].casefold()
        saved = (branch_selection if isinstance(branch_selection, dict)
                 and isinstance(branch_selection.get("repository"), str)
                 and branch_selection["repository"].casefold() == repo_key else None)
        legacy_matches = (isinstance(draft, dict) and isinstance(draft.get("repository"), str)
                          and draft["repository"].casefold() == repo_key
                          and draft.get("base_branch") in names
                          and draft.get("source_branch") in names
                          and draft.get("base_branch") != draft.get("source_branch"))
        missing_saved_branch = False
        if saved is not None:
            saved_base, saved_source = saved.get("base_branch", ""), saved.get("source_branch", "")
            base = saved_base if saved_base in names else ""
            source = saved_source if saved_source in names else ""
            missing_saved_branch = bool((saved_base and not base) or (saved_source and not source))
        elif legacy_matches:
            # Backward compatibility with drafts saved before per-repo memory.
            base, source = draft["base_branch"], draft["source_branch"]
        else:
            # Do not silently choose GitHub's default branch.
            base = ""
            current = info.get("current_branch", "")
            source = current if current in names else ""
        self.base.set(f"origin/{base}" if base else "")
        self.source.set(f"origin/{source}" if source else "")
        draft_matches = bool(legacy_matches and base == draft["base_branch"]
                             and source == draft["source_branch"])
        if draft_matches:
            self.title_var.set(draft.get("title", ""))
            self.body.delete("1.0", "end")
            self.body.insert("1.0", draft.get("body", ""))
            self.draft_context = (info["repository"], base, source)
        else:
            self.title_var.set("")
            self.body.delete("1.0", "end")
            self.draft_context = None

        saved_reviewers = (reviewer_selection if isinstance(reviewer_selection, dict)
                           and isinstance(reviewer_selection.get("repository"), str)
                           and reviewer_selection["repository"].casefold() == repo_key
                           and isinstance(reviewer_selection.get("reviewers"), list) else None)
        if saved_reviewers is not None:
            # Reviewer choices belong to the repository, not one base/source draft.
            self.selected_reviewers = list(saved_reviewers["reviewers"])
        elif draft_matches:
            # Migrate legacy draft reviewers without changing their Copilot default.
            self.selected_reviewers = list(draft.get("reviewers", []))
            if not any(login.casefold() == "copilot" for login in self.selected_reviewers):
                self.selected_reviewers.append("copilot")
        else:
            self.selected_reviewers = ["copilot"]
        self.special_reviewers = {
            login for login in self.selected_reviewers if login.casefold() == "copilot"
        }
        # Saved reviewer choices are only prefills. Reconnecting clears old
        # candidates and validation; Create will re-check them read-only.
        self.reviewers = []
        self.reviewer_results.delete(0, "end")
        self.verified_reviewers.clear()
        self._render_selected_reviewers()
        self.branch_tag_data = []
        self._render_branch_tags()
        self._reset_workflow_view()
        self.account.set(f"Connected as {info['login']} / 已连接 {info['login']}")
        visibility = "private" if info.get("private") else "public"
        if fetch_error:
            self.status.set(f"已连接 {info['repository']} ({visibility})；Fetch 失败，分支可能是缓存 / Fetch failed; cached branches may be stale: {fetch_error}")
        else:
            self.status.set(f"已连接 {info['repository']} ({visibility})；Fetch 完成，已加载 {len(names)} 个远程分支 / Fetched {len(names)} remote branches")
        if missing_saved_branch:
            self.status.set(self.status.get() + "；上次选择的分支已不可用，请重新选择 / A saved branch is unavailable; select it again")
        if info.get("credential_storage_warning"):
            hint = info.get("credential_storage_hint", "")
            self.status.set(self.status.get() + "；Token 未能安全保存，仅本次使用 / Token not saved; session only"
                            + (f"；{hint}" if hint else ""))
        elif info.get("credential_read_warning"):
            self.status.set(self.status.get() + "；无法读取安全凭据，已使用 Git 凭据 / Secure credentials unavailable; Git credential used")
        self.tag_result.configure(
            text="点击 Tags 标签页时再加载远端 Tag / Remote tags load when the Tags tab is opened")
        self.sign_out_button.configure(state="normal")
        self._update_controls()
        if self._tag_tab_is_selected():
            self._queue_branch_tag_load()
        elif self.notebook.select() == str(self.workflow_tab):
            self._queue_workflow_load()

    def fetch_remote(self):
        if not self.repo_info:
            self.status.set("先连接本地仓库 / Connect a local repository first")
            return

        if self.busy:
            return
        self.remote_fresh = False
        self.tags_fresh = False
        self.tag_load_pending = False
        self._invalidate_selection()
        self._reset_workflow_view(preserve_filters=True)
        self.tag_result.configure(text="正在刷新；旧数据已过期 / Refreshing; previous data is stale")

        def work():
            result = self.backend.fetch_remote()
            branches = self.backend.load_branches()
            return result, branches

        self._run_async("Fetch origin，更新本地远程跟踪分支… / Fetching origin…", work, self._fetched,
                        on_error=self._tags_refresh_failed)

    def _fetched(self, result, *, queue_load=True, preserve_tags=False):
        fetch, branches = result
        self.tag_load_pending = False
        old_base = self._selected_remote_branch(self.base)
        old_source = self._selected_remote_branch(self.source)
        self.remote_branches = [item["name"] for item in branches]
        self.remote_branch_shas = {item["name"]: item["sha"] for item in branches}
        self.remote_fresh = True
        self.tags_fresh = bool(fetch.get("tags_fresh"))
        self._filter_branch_options()
        self.base.set(f"origin/{old_base}" if old_base in self.remote_branches else "")
        self.source.set(f"origin/{old_source}" if old_source in self.remote_branches else "")
        if not preserve_tags:
            self.branch_tag_data = []
            self._render_branch_tags()
        self._reset_workflow_view(preserve_filters=True)
        self.comparison = None
        self.inspection = None
        self.files.delete(*self.files.get_children())
        self.file_items = []
        self.file_tree_files.clear()
        self._set_patch("Fetch completed. Compare the selected remote branches.")
        self._clear_commit_history("Compare branches to view source branch history.")
        self.summary.set("Remote branch refs refreshed from origin.")
        self.status.set(
            f"Fetch 完成：{fetch['count']} 个远程分支，新增 {fetch['added']}，更新 {fetch['updated']} / "
            f"Fetch complete: {fetch['count']} branches, {fetch['added']} new, {fetch['updated']} updated")
        if (old_base and old_base not in self.remote_branches) or (old_source and old_source not in self.remote_branches):
            self.status.set(self.status.get() + "；原选分支已不可用，请重新选择 / A selected branch is unavailable; select it again")
        self.tag_result.configure(
            text="点击 Tags 标签页时再加载远端 Tag / Remote tags load when the Tags tab is opened")
        self._update_controls()
        if queue_load and self._tag_tab_is_selected():
            self._queue_branch_tag_load()
        elif queue_load and self.notebook.select() == str(self.workflow_tab):
            self._queue_workflow_load()

    def refresh_tags(self):
        if not self.repo_info or self.busy:
            return
        self.remote_fresh = False
        self.tags_fresh = False
        self.tag_load_pending = False
        self._invalidate_selection()
        self._reset_workflow_view(preserve_filters=True)
        self.tag_result.configure(text="正在刷新；旧数据已过期 / Refreshing; previous data is stale")

        def work():
            result = self.backend.fetch_remote()
            return result, self.backend.load_branches()

        self._run_async("刷新远程分支和 Tags… / Refreshing remote branches and tags…", work,
                        self._tags_branches_refreshed, on_error=self._tags_refresh_failed)

    def _tags_branches_refreshed(self, result):
        self._fetched(result, queue_load=False, preserve_tags=True)
        if self.notebook.select() == str(self.workflow_tab):
            self.workflow_load_pending = True
        self.tag_result.configure(text="分支已刷新，正在刷新 Tags；旧数据已过期 / Refreshing tags; previous data is stale")
        self.load_branch_tags(update_status=False)

    def _tags_refresh_failed(self, error):
        self.remote_fresh = False
        self.tags_fresh = False
        self.tag_load_pending = False
        self.tag_result.configure(text="刷新失败，现有数据已过期；请重试 / Refresh failed; displayed data is stale. Retry.")
        self.status.set(error.message)

    def load_branch_tags(self, *, update_status=True):
        if not self.repo_info:
            self.tag_result.configure(text="先连接本地仓库 / Connect a local repository first")
            return
        if self.tags_fresh:
            self.tag_load_pending = False
            return
        if not self.remote_fresh:
            self.tag_result.configure(text="先 Fetch 分支和远端 Tags / Fetch branches and remote tags first")
            return
        if self.busy:
            self.tag_load_pending = True
            return
        self.tag_load_pending = False
        self._run_async("整理远程分支与可达 Tags… / Mapping remote tags to branches…",
                        self.backend.list_branch_tags, self._branch_tags_loaded,
                        on_error=self._branch_tags_failed, update_status=update_status)

    def _branch_tags_failed(self, error):
        self.tags_fresh = False
        self.tag_load_pending = False
        self.tag_result.configure(text="Tag 加载失败，现有数据已过期；请点击刷新重试 / Tag loading failed; displayed data is stale. Press Refresh to retry.")
        self.status.set(error.message)

    def _branch_tags_loaded(self, result):
        tags = result.get("tags", [])
        branches = result.get("branches", [])
        if (not isinstance(tags, list) or not isinstance(branches, list)
                or any(not isinstance(branch, dict) or not isinstance(branch.get("tag_indexes"), list)
                       or any(type(index) is not int or not 0 <= index < len(tags)
                              for index in branch["tag_indexes"]) for branch in branches)):
            self._branch_tags_failed(DesktopBackendError("tag_list_invalid", "Invalid tag list returned by backend."))
            return
        self.tags_fresh = True
        self.branch_tag_data = [{**branch, "tags": [tags[index] for index in branch["tag_indexes"]]}
                                for branch in branches]
        self._render_branch_tags()
        self._update_controls()

    def _tag_tab_is_selected(self):
        return self.notebook.select() == str(self.tags_tab)

    def _notebook_tab_changed(self, _event=None):
        if self._tag_tab_is_selected():
            self._queue_branch_tag_load()
        elif self.notebook.select() == str(self.workflow_tab):
            self._queue_workflow_load()

    def _queue_branch_tag_load(self):
        if not self.repo_info or not self.remote_fresh or self.tags_fresh:
            return
        self.tag_load_pending = True
        if not self.busy:
            self.load_branch_tags()

    def _workflow_detail_content_configured(self, _event=None):
        scrollregion = self.workflow_detail_canvas.bbox("all")
        if scrollregion is not None:
            self.workflow_detail_canvas.configure(scrollregion=scrollregion)

    def _workflow_detail_canvas_configured(self, event):
        self.workflow_detail_canvas.itemconfigure(self._workflow_detail_window, width=event.width)
        wraplength = max(120, event.width - 48)
        self._workflow_detail_wraplength = wraplength
        for label in self._workflow_detail_labels:
            label.configure(wraplength=wraplength)

    def _workflow_detail_mousewheel(self, event):
        self.workflow_detail_canvas.yview_scroll(-int(event.delta / 120) * 3, "units")
        return "break"

    def _clear_workflow_detail(self):
        for child in self._workflow_detail_content.winfo_children():
            child.destroy()
        self._workflow_detail_labels = []
        self._workflow_detail_content.update_idletasks()
        self.workflow_detail_canvas.yview_moveto(0)

    def _bind_workflow_detail_scroll(self, widget):
        widget.bind("<MouseWheel>", self._workflow_detail_mousewheel)
        widget.bind("<Button-4>", lambda _event: self.workflow_detail_canvas.yview_scroll(-3, "units"))
        widget.bind("<Button-5>", lambda _event: self.workflow_detail_canvas.yview_scroll(3, "units"))

    def _set_workflow_detail_message(self, message):
        self._clear_workflow_detail()
        label = ttk.Label(self._workflow_detail_content, text=message,
                          wraplength=self._workflow_detail_wraplength, justify="left")
        label.pack(fill="x", padx=8, pady=8)
        self._bind_workflow_detail_scroll(label)
        self._workflow_detail_labels.append(label)

    def _add_workflow_detail_card(self, title, lines):
        card = ttk.LabelFrame(self._workflow_detail_content, text=title, padding=8)
        card.pack(fill="x", expand=True, pady=(0, 6))
        self._bind_workflow_detail_scroll(card)
        for line in lines:
            label = ttk.Label(card, text=line, wraplength=self._workflow_detail_wraplength, justify="left")
            label.pack(fill="x", anchor="w", pady=1)
            self._bind_workflow_detail_scroll(label)
            self._workflow_detail_labels.append(label)

    def _clear_workflow_rows(self):
        self.workflow_list.delete(*(str(index) for index in range(len(self.workflow_rows))))
        self.workflow_rows = []
        self._workflow_visible_ids.clear()
        self._workflow_selected_index = None
        self._pending_workflow_approval_row = None
        self.workflow_show_related.set(False)

    def _reset_workflow_view(self, *, preserve_filters=False):
        self.workflow_loaded = False
        self.workflow_load_pending = False
        self.workflow_has_more = False
        self.workflow_refreshed_at = ""
        self._workflow_snapshot_notices = ()
        self._workflow_load_error = False
        self._clear_workflow_rows()
        if not preserve_filters:
            self._workflow_environment = None
            self._workflow_all_statuses = False
        self._rebuild_workflow_environments()
        self._workflow_selected()
        self._render_workflow_result()

    def _queue_workflow_load(self):
        if not self.repo_info or self.workflow_loaded:
            return
        self.workflow_load_pending = True
        if not self.busy:
            self.load_workflow_tags(reset=True, update_status=False)

    def load_workflow_tags(self, *, reset, update_status=True):
        if not self.repo_info:
            self.workflow_result.configure(text="先连接仓库 / Connect a repository first")
            return
        if not reset and not (self.workflow_loaded and self.workflow_has_more):
            return
        if self.busy:
            if reset:
                self.workflow_load_pending = True
            return
        self.workflow_load_pending = False
        workflow_name = self.workflow_name.get().strip()
        if not workflow_name:
            workflow_name = default_workflow_name(self.repo_info["repository"])
            self.workflow_name.set(workflow_name)
        self._run_async("读取 Workflow Tag 和部署状态… / Loading workflow tags and deployments…",
                        lambda: self.backend.list_workflow_tag_runs(reset=reset, workflow_name=workflow_name),
                         lambda result: self._workflow_tags_loaded(result, reset=reset,
                                                                    update_status=update_status),
                         on_error=lambda error: self._workflow_load_failed(
                             error, reset=reset, update_status=update_status),
                        update_status=update_status)

    @staticmethod
    def _workflow_job_groups(run):
        groups = {"success": [], "pending": [], "failed": [], "other": []}
        for job in run.get("jobs", []):
            state = job.get("state", "unknown")
            label = job.get("environment") or "环境未知: " + job.get("job_name", "")
            if state == "success":
                label += " ✓" if job.get("sync_confirmed") else " (同步未确认)"
                group = "success"
            elif state in ("waiting", "in_progress"):
                group = "pending"
            elif state in WORKFLOW_JOB_FAILURES:
                group = "failed"
            else:
                group = "other"
            groups[group].append((label, state, job))
        # Put real failures ahead of cancellations so the most actionable
        # environment stays visible in the width-limited summary column.
        groups["failed"].sort(key=lambda item: item[1] == "cancelled")
        return groups

    @staticmethod
    def _workflow_compact(values):
        text = ", ".join(values)
        return text if len(text) <= 150 else text[:147] + "…"

    @classmethod
    def _workflow_branch_summary(cls, branches):
        if not branches.get("available"):
            return "未能关联 / unavailable"
        exact = branches.get("exact", [])
        related = branches.get("related", [])
        if exact:
            return f"头匹配 {branches.get('exact_count', len(exact))}: " + cls._workflow_compact(
                ["origin/" + name for name in exact])
        if related:
            return f"关联 {branches.get('related_count', len(related))}: " + cls._workflow_compact(
                ["origin/" + name for name in related])
        return "无关联分支 / No reachable branches"

    @staticmethod
    def _workflow_local_time(value):
        try:
            return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone().strftime("%Y-%m-%d %H:%M %z")
        except (ValueError, AttributeError, OSError):
            return value or "—"

    @staticmethod
    def _workflow_job_instant(value):
        if isinstance(value, str) and len(value) <= 64 and WORKFLOW_JOB_TIMESTAMP.fullmatch(value):
            try:
                return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(timezone.utc)
            except (ValueError, OverflowError):
                pass
        return None

    @classmethod
    def _workflow_job_time(cls, job):
        state = job.get("state")
        if state == "success":
            sync = cls._workflow_job_instant(job.get("sync_completed_at"))
            if sync is not None:
                return sync, "Argo 同步与健康检查 / Argo sync & health"
        if state in WORKFLOW_JOB_TERMINAL:
            end = cls._workflow_job_instant(job.get("completed_at"))
            if end is not None:
                return end, "Job 完成 / Job completion"
        return None, ""

    @staticmethod
    def _workflow_display_job_time(instant):
        if instant is not None:
            try:
                local = instant.astimezone()
                return f"{local.year:04d}-{local:%m-%d %H:%M} {local.strftime('%z')[:5]}"
            except (ValueError, OverflowError, OSError):
                pass
        return "—"

    @staticmethod
    def _workflow_job_environments(job):
        name = job.get("environment")
        if not isinstance(name, str) or not name.strip():
            return ()
        name = name.strip()
        segment = next((part.strip() for part in reversed(name.split("/")) if part.strip()), "")
        return (name, segment) if segment else (name,)

    def _rebuild_workflow_environments(self):
        dynamic = {}
        reserved = {key for key, _ in WORKFLOW_ENVIRONMENTS}
        for row in self.workflow_rows:
            if row.get("jobs_error"):
                continue
            for job in row.get("jobs", []):
                for name in self._workflow_job_environments(job):
                    if name.casefold() not in reserved:
                        dynamic.setdefault(name.casefold(), name)
        key = self._workflow_environment
        if key not in reserved and key not in dynamic:
            dynamic[key] = self.workflow_environment_box.get()
        # Tk's readonly entry resolves labels to indices, so keep each distinct
        # even if a real environment happens to have the translated All label.
        labels = {label for _, label in WORKFLOW_ENVIRONMENTS}
        options = list(WORKFLOW_ENVIRONMENTS)
        for identity, label in sorted(dynamic.items()):
            while label in labels:
                label += " (Env)"
            labels.add(label)
            options.append((identity, label))
        self._workflow_environment_options = options
        self.workflow_environment_box.configure(values=[label for _, label in options])
        self.workflow_environment_box.current(next(i for i, (identity, _) in enumerate(options) if identity == key))
        self.workflow_status_box.current(int(self._workflow_all_statuses))

    def _workflow_environment_changed(self, _event=None):
        index = self.workflow_environment_box.current()
        if index < 0:
            return
        key, _label = self._workflow_environment_options[index]
        if key == self._workflow_environment:
            return
        self._workflow_environment = key
        self._workflow_all_statuses = False
        self.workflow_status_box.current(0)
        self._project_workflow_rows()

    def _workflow_status_changed(self, _event=None):
        if self._workflow_environment is not None:
            self._workflow_all_statuses = self.workflow_status_box.current() == 1
            self._project_workflow_rows()

    def _workflow_representative_job(self, row):
        if row.get("jobs_error"):
            return None, None
        representative, latest = None, None
        for job in row.get("jobs", []):
            if not self._workflow_all_statuses and job.get("state") != "success":
                continue
            if not any(self._workflow_environment == name.casefold() for name in self._workflow_job_environments(job)):
                continue
            instant, _ = self._workflow_job_time(job)
            if representative is None or (instant is not None and (latest is None or instant > latest)):
                representative, latest = job, instant
        return representative, latest

    @staticmethod
    def _workflow_run_identity(row):
        return row.get("tag"), row.get("id"), row.get("run_attempt", 1)

    def _workflow_tags_loaded(self, result, *, reset, update_status=True):
        self.workflow_load_pending = False
        rows = result.get("runs", []) if isinstance(result, dict) else None
        if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
            self._workflow_load_failed(
                DesktopBackendError("workflow_invalid", "Invalid workflow data returned by backend."),
                reset=reset, update_status=update_status)
            return
        restore = None
        if reset:
            _, selected_row = self._workflow_visible_selection()
            if selected_row is not None:
                restore = self._workflow_run_identity(selected_row)
            self._clear_workflow_rows()
            self.workflow_refreshed_at = datetime.now().astimezone().strftime("%Y-%m-%d %H:%M:%S %z")
        self.workflow_loaded = True
        self._workflow_load_error = False
        self.workflow_has_more = bool(result.get("has_more"))
        self._workflow_snapshot_notices = tuple(message for condition, message in (
            (result.get("scan_limited"), "已达到历史扫描上限 / History scan limit reached."),
            (result.get("warning"), "部分历史加载失败，可继续重试 / Some history could not be loaded; retry is available."),
        ) if condition)
        for row in rows:
            self.workflow_list.insert("", "end", iid=str(len(self.workflow_rows)), text=row.get("tag", ""))
            self.workflow_rows.append(dict(row))  # Approval state belongs to this snapshot only.
        self._rebuild_workflow_environments()
        if update_status:
            self.status.set("Workflow 数据已加载 / Workflow data loaded")
        self._project_workflow_rows(restore=restore, default_preview=reset)

    def _workflow_default_values(self, row):
        groups = self._workflow_job_groups(row)
        state = row.get("status") or "unknown"
        if row.get("conclusion"):
            state += " / " + row["conclusion"]
        markers = (("success", "✓"), ("pending", "◷"), ("failed", "✕"), ("other", "·"))
        counts = " · ".join(f"{marker}{len(groups[key])}" for key, marker in markers if groups[key])
        unavailable = "读取失败 / unavailable" if row.get("jobs_error") else "—"
        return (state, counts or unavailable, self._workflow_local_time(row.get("created_at"))), bool(groups["failed"])

    def _project_workflow_rows(self, *, restore=None, default_preview=False):
        tree = self.workflow_list
        old_selection = self._workflow_visible_selection()[0]
        filtered = self._workflow_environment is not None
        for column, title in zip(("state", "environment", "time"), (
            ("Job 状态 / Job status", "环境 / Env", "部署时间 / Deploy time") if filtered
            else ("状态 / Status", "Env / 部署", "创建时间 / Created")
        )):
            tree.heading(column, text=title)
        dated, undated = [], []
        restored = None
        for index, row in enumerate(self.workflow_rows):
            iid = str(index)
            instant = None
            if filtered:
                job, instant = self._workflow_representative_job(row)
                if job is None:
                    continue
                state = job.get("state") or "unknown"
                values = (state, self._workflow_job_environments(job)[0], self._workflow_display_job_time(instant))
                failed = state in WORKFLOW_JOB_FAILURES
            else:
                values, failed = self._workflow_default_values(row)
            tree.item(iid, values=(*values, f"#{row.get('run_number', '')} / {row.get('run_attempt', 1)}"),
                      tags=("has_failures",) if failed else ())
            if instant is None:
                undated.append(iid)
            else:
                dated.append((instant, iid))
            if restore is not None and self._workflow_run_identity(row) == restore:
                restored = iid
        dated.sort(key=lambda item: item[0], reverse=True)
        ordered = [iid for _, iid in dated] + undated
        visible = set(ordered)
        selected = old_selection if old_selection in visible else restored
        authorize_default = default_preview and not filtered and selected is None and bool(ordered)
        if authorize_default:
            selected = ordered[0]
        # set_children reorders/reattaches source IDs and detaches all others.
        # Explicitly remove hidden selection/focus before Tk queues selection events.
        for iid in tree.selection():
            if iid != selected:
                tree.selection_remove(iid)
        if (old_selection is not None and old_selection not in visible) or tree.focus() not in visible:
            tree.focus("")
        tree.set_children("", *ordered)
        self._workflow_visible_ids = visible
        if selected is not None and tree.selection() != (selected,):
            tree.selection_set(selected)
            tree.focus(selected)
            tree.see(selected)
        self._workflow_selected()
        self._render_workflow_result()
        if authorize_default:
            self._authorize_workflow_approvals(selected)

    def _render_workflow_result(self):
        if not self.workflow_loaded and not self._workflow_load_error:
            self.workflow_result.configure(text="打开页面时加载 / Loaded when opened")
            return
        loaded, shown = len(self.workflow_rows), len(self._workflow_visible_ids)
        lines = [f"{self.workflow_name.get().strip()} · 已加载 {loaded} 个 Tag · 当前显示 {shown} 个 / "
                 f"{loaded} tags loaded · {shown} shown · 首批刷新 / First batch: {self.workflow_refreshed_at or '—'}",
                 "仅在已加载记录内筛选 / Filters apply only to loaded records. "
                 "仅匹配当前远端 Tag 和目标提交、每 Tag 一个运行；状态不会自动更新，Job 成功不代表当前环境版本。 "
                 "/ Current remote tags and target commits only, one run per tag; not live. Job success does not identify the current deployment."]
        if self._workflow_load_error:
            lines.append("Workflow 加载失败；已有数据显示可能已过时 / Load failed; displayed data may be stale")
        elif not shown:
            if self._workflow_environment is not None:
                lines.append(WORKFLOW_NO_MATCH)
                if self.workflow_has_more:
                    lines.append("可加载更多 / More records can be loaded")
            else:
                lines.append(WORKFLOW_EMPTY)
        jobs_unavailable = sum(bool(row.get("jobs_error")) for row in self.workflow_rows)
        branches_unavailable = sum(not (row.get("branches") or {}).get("available") for row in self.workflow_rows)
        lines.extend(self._workflow_snapshot_notices)
        if jobs_unavailable:
            lines.append(f"{jobs_unavailable} 条的部署 Job 未能读取，可刷新重试 / Jobs unavailable for {jobs_unavailable} runs.")
        if branches_unavailable:
            lines.append(f"{branches_unavailable} 条的分支关联不可用 / Branch associations unavailable for {branches_unavailable} runs.")
        self.workflow_result.configure(text="\n".join(lines))

    def _workflow_load_failed(self, error, *, reset=True, update_status=True):
        self.workflow_load_pending = False
        self._workflow_load_error = True
        if reset:
            self.workflow_has_more = False  # The previous backend cursor may no longer be valid.
        if update_status:
            self.status.set(error.message)
        self._workflow_selected()
        self._render_workflow_result()

    def _workflow_visible_selection(self):
        selected = self.workflow_list.selection()
        if selected and selected[0] in self._workflow_visible_ids:
            iid = selected[0]
            return iid, self.workflow_rows[int(iid)]
        return None, None

    def _workflow_selected(self, _event=None):
        iid, row = self._workflow_visible_selection()
        if self._pending_workflow_approval_row is not row:
            self._pending_workflow_approval_row = None
        if self._workflow_selected_index != iid:
            self.workflow_show_related.set(False)
            self._workflow_selected_index = iid
        if row is None:
            message = WORKFLOW_SELECT_RUN
            if not self._workflow_visible_ids:
                if self._workflow_load_error:
                    message = "Workflow 加载失败 / Workflow load failed"
                elif self.workflow_loaded:
                    message = WORKFLOW_NO_MATCH if self._workflow_environment is not None else WORKFLOW_EMPTY
            self._set_workflow_detail_message(message)
            self._update_controls()
            return

        self._clear_workflow_detail()
        self._add_workflow_detail_card("运行摘要与触发者 / Run summary & trigger actor", [
            f"Tag / ref: {row.get('tag') or '—'}",
            f"Workflow 状态 / Workflow status: {row.get('status') or 'unknown'} / {row.get('conclusion') or '—'}",
            f"运行编号 / Run: #{row.get('run_number') or '—'} · 尝试 / attempt {row.get('run_attempt', 1)} · "
            f"创建时间 / Created: {self._workflow_local_time(row.get('created_at'))}",
            f"触发者 / Run actor: {row.get('actor') or '—'}",
            "触发者是启动运行的账号，不代表审批人或部署执行者。 / The actor triggered this run; it is not an approver or deployment executor.",
        ])

        approval_state = row.get("approval_state", "not_loaded")
        approval_lines = []
        if approval_state == "loading":
            approval_lines.append("读取中 / Loading…")
        elif approval_state == "not_loaded":
            if self._pending_workflow_approval_row is row:
                approval_lines.append("等待读取审批记录 / Review history queued")
            else:
                approval_lines.append("选择此行读取审批记录 / Select this row to read review history")
        elif approval_state == "unavailable":
            approval_lines.append("审批记录不可用，无法确认审批人 / Review history unavailable")
        else:
            approvals = row.get("approvals", {})
            records = approvals.get("records", [])
            if not records:
                approval_lines.append("未找到审批记录 / No review records found")
            for record in records:
                state = {"approved": "已批准", "rejected": "已拒绝", "pending": "待审批"}.get(record["state"], record["state"])
                approval_lines.append(
                    f"{record['environment']} · {state} / {record['state']}: @{record['user']}")
            if approvals.get("truncated"):
                approval_lines.append("审批记录已截断 / Review history truncated")
        approval_lines.append(
            "记录按 Workflow 运行返回，可能包含其他重跑尝试；审批人不等同于实际执行者。"
            " / History is returned for the workflow run and may include other attempts; approvers are not deployment executors.")
        self._add_workflow_detail_card("环境审批 / Environment approvals", approval_lines)

        groups = self._workflow_job_groups(row)
        job_lines = []
        if row.get("jobs_error"):
            job_lines.append("部署 Job 未能读取 / Deployment jobs unavailable")
        elif not row.get("jobs"):
            job_lines.append("没有检测到部署 Job（可能尚未运行或 Job 名称不同） / No deploy jobs detected (not run yet or job names differ)")
        else:
            for key, title in (("success", "成功 / Succeeded"), ("pending", "等待或运行 / Waiting or running"),
                               ("failed", "失败或取消 / Failed or cancelled"), ("other", "跳过或其他 / Skipped or other")):
                items = groups[key]
                job_lines.append(title + (":" if items else ": —"))
                for name, state, job in items:
                    instant, source = self._workflow_job_time(job)
                    time_text = self._workflow_display_job_time(instant)
                    if state == "waiting":
                        time_text += " · 未开始 / Not started"
                    elif time_text != "—":
                        time_text += f" · {source}"
                        if state != "success":
                            time_text += " · 非成功部署 / Not a successful deployment"
                    job_lines.append(f"{name} ({state}) · {time_text}")
        job_lines.append(
            "✓ 表示该次 Job 的 Argo 同步及健康检查步骤成功；同步未确认不代表失败。"
            "Job 成功不保证环境当前仍运行该版本。 / ✓ means this job's Argo sync and health checks succeeded; unconfirmed sync is not a failure, and job success does not prove the environment still runs this version.")
        self._add_workflow_detail_card("部署 Job / Deployment jobs", job_lines)

        branches = row.get("branches") or {}
        branch_lines = []
        if not branches.get("available"):
            branch_lines.append("关联分支不可用（可能未 Fetch 到该提交） / Branch association unavailable (commit may not be fetched)")
        else:
            exact = branches.get("exact", [])
            exact_count = branches.get("exact_count", len(exact))
            branch_lines.append(f"已 Fetch 的分支头匹配（{exact_count}） / Fetched branch-tip matches ({exact_count}): "
                                + (", ".join("origin/" + name for name in exact) or "—"))
            if exact_count > len(exact):
                branch_lines.append(f"分支头匹配列表已截断，共 {exact_count} 个 / Tip match list truncated ({exact_count} total)")
            related = branches.get("related", [])
            count = branches.get("related_count", 0)
            if self.workflow_show_related.get() or not exact:
                branch_lines.append(f"其他关联分支（关联 {count}） / Other associated branches ({count}): "
                                    + (", ".join("origin/" + name for name in related) or "—"))
                if count > len(related):
                    branch_lines.append(f"关联分支列表已截断，共 {count} 个 / Association list truncated ({count} total)")
            else:
                branch_lines.append(f"其他关联分支（关联 {count}） / Other associated branches ({count})（可展开 / expand to view）")
        branch_lines.append("关联分支不代表 Tag 创建来源。 / Branch associations do not prove where the tag was created.")
        self._add_workflow_detail_card("分支关联 / Branch associations", branch_lines)

        self._update_controls()

    def _workflow_mouse_selected(self, event):
        tree = self.workflow_list
        if tree.identify_region(event.x, event.y) in ("tree", "cell"):
            self._authorize_workflow_approvals(tree.identify_row(event.y))

    def _workflow_key_selected(self, _event):
        self._authorize_workflow_approvals(self.workflow_list.focus())

    def _authorize_workflow_approvals(self, iid):
        selected, row = self._workflow_visible_selection()
        if row is not None and iid == selected and row.get("approval_state", "not_loaded") == "not_loaded":
            self._queue_workflow_approvals(row)

    def _queue_workflow_approvals(self, row):
        run_id = row.get("id")
        if type(run_id) is not int or run_id <= 0 or not self.repo_info:
            row["approval_state"] = "unavailable"
            self._workflow_selected()
            return
        if self.busy:
            self._pending_workflow_approval_row = row
            self._workflow_selected()
            return
        self._pending_workflow_approval_row = None
        row["approval_state"] = "loading"
        repository = self.repo_info["repository"]

        def still_current():
            return (self.repo_info and self.repo_info.get("repository") == repository
                    and any(item is row for item in self.workflow_rows))

        def rerender_if_selected():
            if self._workflow_visible_selection()[1] is row:
                self._workflow_selected()

        def loaded(result):
            if not still_current():
                return
            records = result.get("records") if isinstance(result, dict) else None
            valid = (isinstance(records, list) and len(records) <= 500
                     and all(isinstance(item, dict) and isinstance(item.get("environment"), str)
                             and item.get("state") in ("approved", "rejected", "pending")
                             and isinstance(item.get("user"), str) for item in records))
            if not valid:
                row["approval_state"] = "unavailable"
                self.status.set("审批记录响应无效 / Invalid environment review history")
            else:
                row["approval_state"] = "loaded"
                row["approvals"] = result
                self.status.set("环境审批记录已读取 / Environment review history loaded")
            rerender_if_selected()

        def failed(error):
            if not still_current():
                return
            row["approval_state"] = "unavailable"
            self.status.set(error.message)
            rerender_if_selected()

        self._run_async("读取环境审批记录… / Loading environment review history…",
                        lambda: self.backend.workflow_run_approvals(run_id), loaded, on_error=failed)
        rerender_if_selected()

    def _open_workflow_run(self):
        _, row = self._workflow_visible_selection()
        run_id = row.get("id") if row is not None else None
        if self.repo_info and type(run_id) is int and run_id > 0:
            webbrowser.open(f"https://github.com/{self.repo_info['repository']}/actions/runs/{run_id}")

    def _tag_branch_filter_changed(self, *_args):
        self._tag_branch_default_active = False
        self._render_branch_tags()

    def _tag_filter_changed(self, *_args):
        self.tag_show_related.set(False)
        self._render_branch_tags()
        self._update_controls()

    @staticmethod
    def _matches_branch_filter(name, query):
        name = name.casefold()
        if query.startswith("origin/"):
            name = "origin/" + name
        if "*" in query or "?" in query:
            return fnmatch.fnmatchcase(name, query)
        return query in name

    def _tag_list_resized(self, event):
        if event.width == self._tag_canvas_width:
            return
        self._tag_canvas_width = event.width
        if self._tag_resize_after_id:
            self.after_cancel(self._tag_resize_after_id)
        self._tag_resize_after_id = self.after(120, self._redraw_resized_tags)

    def _redraw_resized_tags(self):
        self._tag_resize_after_id = None
        self._render_branch_tags(preserve_scroll=True)

    def _tag_list_mousewheel(self, event):
        self.tag_list.yview_scroll(-int(event.delta / 120) * 3, "units")
        return "break"

    def _render_branch_tags(self, *, preserve_scroll=False):
        current_message = str(self.tag_result.cget("text"))
        stale_message = current_message if not self.tags_fresh and "过期" in current_message else ""
        position = self.tag_list.yview()[0] if preserve_scroll else 0.0
        self.tag_list.delete("all")
        self.tag_header.delete("all")
        self.tag_rows.clear()
        width = max(self.tag_list.winfo_width(), 500)
        branch_width = min(220, max(140, width // 4))
        action_width = 140
        tags_width = max(80, width - branch_width - action_width - 24)
        action_x = branch_width + tags_width + 16
        self.tag_header.create_text(8, 14, anchor="w", text="远程 Branch / Remote branch")
        self.tag_header.create_text(branch_width + 8, 14, anchor="w", text="关联 Tags / Reachable tags")
        self.tag_header.create_text(action_x, 14, anchor="w", text="操作 / Action")
        branch_query = self.tag_branch_search.get().strip().casefold()
        tag_query = self.tag_search.get().strip().casefold()
        # The default branch filter is suspended for Tag searches, but an
        # explicitly entered branch filter continues to narrow the results.
        effective_branch_query = "" if tag_query and self._tag_branch_default_active else branch_query
        exact = []
        related = []
        for branch in self.branch_tag_data:
            name = branch.get("name", "")
            tags = branch.get("tags", [])
            if effective_branch_query and not self._matches_branch_filter(name, effective_branch_query):
                continue
            if tag_query:
                matching_tags = [tag for tag in tags if tag_query in tag.get("name", "").casefold()]
                if not matching_tags:
                    continue
                branch_sha = branch.get("sha", "").casefold()
                tip_tags = [tag for tag in matching_tags if branch_sha
                            and isinstance(tag.get("sha"), str) and tag["sha"].casefold() == branch_sha]
                tip_match = bool(tip_tags)
                shown_tags = matching_tags[:5]
                if tip_match and not any(tag in tip_tags for tag in shown_tags):
                    shown_tags = matching_tags[:4] + [tip_tags[0]]
                (exact if tip_match else related).append((branch, shown_tags, tip_match))
            else:
                pom_branch = bool(self.repo_info and uses_pom_tag_suggestion(self.repo_info.get("repository"), name))
                if not tags and (not branch_query or self._tag_branch_default_active) and not pom_branch:
                    continue
                exact.append((branch, tags[:5], False))
        visible = exact + (related if tag_query and self.tag_show_related.get() else [])
        rendered = 0
        y = 0
        for branch, shown_tags, tip_match in visible:
            name = branch.get("name", "")
            tag_names = ", ".join(tag.get("name", "") for tag in shown_tags) or "— 无 Tag / no tags —"
            relation = ("分支头匹配 / Fetched tip match" if tip_match else
                        "关联分支 / Reachable branch" if tag_query else "")
            branch_label = f"origin/{name}" + ("\n" + relation if relation else "")
            branch_item = self.tag_list.create_text(
                8, y + 8, anchor="nw", text=branch_label, width=branch_width - 12)
            tag_item = self.tag_list.create_text(
                branch_width + 8, y + 8, anchor="nw", text=tag_names, width=tags_width)
            self.tag_list.create_text(action_x, y + 8, anchor="nw", text="创建 Tag / Create tag",
                                      fill="#0969da", width=action_width - 8)
            branch_box = self.tag_list.bbox(branch_item)
            tag_box = self.tag_list.bbox(tag_item)
            row_bottom = max(y + 34, (branch_box[3] if branch_box else y) + 8,
                             (tag_box[3] if tag_box else y) + 8)
            self.tag_list.create_line(0, row_bottom, width, row_bottom, fill="#e5e9ef")
            self.tag_rows[str(rendered)] = {"branch": branch, "tags": tag_names,
                                            "relation": relation, "tag_item": tag_item, "top": y,
                                            "bottom": row_bottom, "action_x": action_x}
            rendered += 1
            y = row_bottom + 1
        self.tag_list.configure(scrollregion=(0, 0, width, max(y, 1)))
        self.tag_list.yview_moveto(position)
        if not self.branch_tag_data:
            self.tag_result.configure(text="尚未加载分支 Tag / Branch tags have not been loaded")
        elif tag_query:
            scope = "（搜索全部分支）" if self._tag_branch_default_active else "（按 Branch 筛选）"
            self.tag_result.configure(
                text=f"{scope} 分支头匹配 {len(exact)} 个，其他关联分支 {len(related)} 个；"
                     "可勾选显示关联分支。匹配不代表创建来源。 / "
                     f"{len(exact)} fetched tip matches, {len(related)} other reachable branches")
        else:
            self.tag_result.configure(
                text=f"找到 {rendered} 个匹配分支；每行最多 5 个关联 Tag（不代表创建分支） / "
                     f"{rendered} matching branches; up to 5 reachable tags per row")
        if stale_message:
            self.tag_result.configure(text=stale_message)

    def _tag_list_click(self, event):
        if self.busy or not self.repo_info or not self.remote_fresh or not self.tags_fresh:
            return
        x = self.tag_list.canvasx(event.x)
        y = self.tag_list.canvasy(event.y)
        for row in self.tag_rows.values():
            if row["top"] <= y < row["bottom"] and x >= row["action_x"]:
                self.confirm_create_tag(row["branch"])
                return "break"

    def confirm_create_tag(self, branch_info):
        branch = branch_info.get("name", "")
        target_sha = self.remote_branch_shas.get(branch, branch_info.get("sha", ""))
        if self.busy or not self.repo_info or not self.remote_fresh or not self.tags_fresh or not branch or not target_sha:
            self.tag_result.configure(text="请先 Fetch 并选择有效远程分支 / Fetch and select a valid remote branch first")
            return
        tag_name = tk.StringVar()
        dialog = tk.Toplevel(self)
        dialog.title("创建远端 Tag / Create remote tag")
        dialog.transient(self)
        dialog.geometry("600x280")
        frame = ttk.Frame(dialog, padding=12)
        frame.pack(fill="both", expand=True)
        frame.columnconfigure(0, weight=1)
        ttk.Label(frame, text=(f"仓库 / Repository: {self.repo_info['repository']}\n"
                               f"目标分支 / Branch: origin/{branch}\n"
                               f"目标 Commit / Commit: {target_sha}"),
                  justify="left").grid(row=0, column=0, sticky="w")
        ttk.Label(frame, text="Tag 名 / Tag name").grid(row=1, column=0, sticky="w", pady=(12, 4))
        name_entry = ttk.Entry(frame, textvariable=tag_name)
        name_entry.grid(row=2, column=0, sticky="ew")
        suggestion_status = ttk.Label(frame, text="", wraplength=560)
        suggestion_status.grid(row=3, column=0, sticky="w", pady=(6, 0))
        bar = ttk.Frame(frame)
        bar.grid(row=4, column=0, sticky="e", pady=(16, 0))
        ttk.Button(bar, text="取消 / Cancel", command=dialog.destroy).pack(side="right", padx=4)
        create_button = ttk.Button(bar, text="确认创建远端 Tag / Create remote tag",
                                   state="disabled", style="Accent.TButton")
        create_button.pack(side="right", padx=4)
        pom_suggestion = uses_pom_tag_suggestion(self.repo_info["repository"], branch)
        refresh_suggestion = branch == "env-d1"
        pending = {"suggestion": pom_suggestion or refresh_suggestion or branch in self.tag_suggestion_branches}

        def update_create_button(*_args):
            if dialog.winfo_exists():
                create_button.configure(state="normal" if tag_name.get().strip() and not pending["suggestion"] else "disabled")

        def confirm():
            name = tag_name.get().strip()
            if not name or pending["suggestion"]:
                return
            dialog.destroy()
            self._run_async(
                "检查远端 Tag 重名并创建… / Checking for a remote tag name conflict…",
                lambda: self.backend.create_remote_tag(branch, name, confirmed=True),
                self._tag_created,
                on_error=self._tag_create_failed,
            )

        create_button.configure(command=confirm)
        tag_name.trace_add("write", update_create_button)

        def activate_dialog(event):
            if event.widget is dialog:
                try:
                    dialog.grab_set()
                    name_entry.focus_set()
                except tk.TclError:
                    self.status.set("无法锁定 Tag 窗口；可继续编辑或取消 / Could not make the tag dialog modal")

        dialog.bind("<Map>", activate_dialog, add="+")

        if pending["suggestion"]:
            suggestion_status.configure(text=("正在读取所选分支的 pom.xml… / Reading the selected branch's pom.xml…"
                                              if pom_suggestion else
                                              "正在 Fetch 整个远端仓库的 Tag… / Fetching all origin tags…"
                                              if refresh_suggestion else
                                              "正在读取整个远端仓库的 Tag… / Checking all origin tags…"))

            def suggestion_loaded(result):
                pending["suggestion"] = False
                if not dialog.winfo_exists():
                    return
                suggestion = result.get("suggestion", "")
                if suggestion:
                    if not tag_name.get().strip():
                        tag_name.set(suggestion)
                    if result.get("source") == "pom":
                        message = "默认值来自所选分支的 pom.xml；创建前仍会检查重名 / Suggested from pom.xml; duplicates are checked"
                    elif result.get("source") == "refreshed_tags":
                        message = "已重新 Fetch 并按远端版本建议；创建前仍会检查重名 / Refreshed origin tags; duplicates are checked"
                    elif result.get("source") == "cached_tags":
                        message = "按上次同步的远端 Tag 建议；创建前会检查重名 / Suggested from last fetched tags; duplicates are checked"
                    else:
                        message = "已按远端版本建议；创建前仍会检查重名 / Suggested from origin; duplicates are checked before creation"
                    suggestion_status.configure(text=message)
                else:
                    suggestion_status.configure(
                        text="远端没有同格式 Tag，请手动输入 / No matching origin tags; enter a name manually")
                update_create_button()

            def suggestion_failed(error):
                pending["suggestion"] = False
                if not dialog.winfo_exists():
                    return
                suggestion_status.configure(text=(
                    "无法读取 pom.xml 版本，请手动输入 / Could not read pom.xml version; enter a name manually"
                    if pom_suggestion else
                    "无法读取远端版本，请手动输入 / Could not check origin versions; enter a name manually"))
                self.status.set(error.message)
                update_create_button()

            self._run_async(("读取分支 pom.xml 版本… / Reading branch pom.xml version…" if pom_suggestion else
                             "Fetch 远端 Tag 并读取版本… / Fetching origin tag versions…" if refresh_suggestion else
                             "读取远端 Tag 版本… / Checking origin tag versions…"),
                            lambda: self.backend.suggest_tag_name(branch), suggestion_loaded,
                            on_error=suggestion_failed)

    def _tag_created(self, result):
        self.tags_fresh = False
        self._reset_workflow_view(preserve_filters=True)
        self.tag_result.configure(
            text=f"已在 GitHub 创建 Tag {result.get('tag')} → origin/{result.get('branch')} / "
                 "Remote tag created at the selected branch tip")
        self._update_controls()
        self.load_branch_tags()

    def _tag_create_failed(self, error):
        if error.code in ("branch_changed", "branch_unverified"):
            self.remote_fresh = False
        if error.code in ("tag_exists", "github_write_uncertain"):
            self.tags_fresh = False
        self.tag_result.configure(
            text=f"远端 Tag 创建未成功：{error.message} / Remote Tag creation was not confirmed.")
        self.status.set(error.message)
        self._update_controls()
        messagebox.showerror(
            "远端 Tag 创建失败 / Remote Tag creation failed",
            error.message + ("\n请先到 GitHub 核实 Tag 是否已创建，再决定是否重试。"
                             if error.code == "github_write_uncertain" else ""),
            parent=self,
        )

    def _branch_selection_changed(self, _event=None):
        self._invalidate_selection()
        base = self._selected_remote_branch(self.base)
        source = self._selected_remote_branch(self.source)
        if not self.repo_info or not self.remote_fresh or self.busy or not (base or source):
            if base or source:
                self.status.set("分支已选择；请按比较按钮 / Branch selected; press Compare")
            return
        self._run_async("记住此仓库的分支选择… / Remembering branch selection…",
                        lambda: self.backend.remember_branch_selection(base, source),
                        self._branch_selection_saved,
                        on_error=self._branch_selection_save_failed)

    def _branch_selection_saved(self, _result):
        self.status.set("已记住此仓库的分支选择；请按比较按钮 / Branch selection saved; press Compare")

    def _branch_selection_save_failed(self, error):
        self.status.set("分支选择未能保存；选择仍可用于比较 / Branch selection could not be saved; it can still be compared")
        messagebox.showwarning("分支选择未保存 / Branches not saved", error.message, parent=self)

    def compare(self):
        if not self.repo_info or not self.remote_fresh or self.busy or self._branch_input_pending():
            return
        base, source = self._selected_remote_branch(self.base), self._selected_remote_branch(self.source)
        if not base or not source or base == source or base not in self.remote_branches or source not in self.remote_branches:
            self.status.set("请选择两个不同的远程分支 / Choose two distinct remote branches")
            return
        self._invalidate_selection()
        self._run_async("读取远程比较… / Comparing remote branches…",
                        lambda: self.backend.compare(base, source), self._compared)

    def _compared(self, result):
        context = (self.repo_info["repository"], result.get("base"), result.get("source"))
        # Repository-scoped reviewer choices survive branch changes; validation does not.
        self.verified_reviewers.clear()
        self._render_selected_reviewers()
        self.comparison = result
        self.inspection = None
        self.reviewer_results.delete(0, "end")
        self.reviewers = []
        if self.draft_context != context:
            self.title_var.set(result.get("default_title", ""))
            self.body.delete("1.0", "end")
            self.body.insert("1.0", result.get("default_body", ""))
        self.draft_context = context
        self.file_items = list(result.get("files", []))
        self._render_file_tree()
        self._set_patch("Select a changed file to view its remote patch.")
        self.summary.set(
            f"{result.get('status', 'unknown')} · +{result.get('ahead_by', '?')} / "
            f"-{result.get('behind_by', '?')} commits · {len(self.file_items)} files · "
            f"complete={result.get('complete')}\n{result.get('base_sha', '')[:7]}...{result.get('source_sha', '')[:7]}")
        self.source_commit_items = list(result.get("source_commits", []))
        self._commit_detail_cache.clear()
        self._pending_commit_sha = None
        self.commit_list.delete(*self.commit_list.get_children())
        for index, item in enumerate(self.source_commit_items):
            self.commit_list.insert("", "end", iid=str(index), text=item.get("sha", "")[:8],
                                    values=(item.get("authored_at", ""), item.get("author", ""),
                                            item.get("subject", "")))
        truncated = "（最多 100 条） / (maximum 100)" if result.get("source_commits_truncated") else ""
        self.commit_summary.set(f"{len(self.source_commit_items)} 条来源分支提交 {truncated}")
        self._set_text(self.commit_view, "选择提交查看完整说明 / Select a commit to view its message")
        self.pr_result.configure(text="")
        self.pr_link.configure(text="")
        self.result_url = ""
        if result.get("complete"):
            self.status.set("远程比较完成 / Remote comparison complete")
        else:
            self.status.set("远程比较不完整，PR 操作不可用 / Incomplete comparison; PR actions are disabled")
        self._update_controls()
        if result.get("complete"):
            self.pr_result.configure(text="检查匹配的开放 PR… / Checking for a matching open PR…")
            self.inspect()

    def _clear_commit_history(self, summary):
        self.source_commit_items = []
        self._commit_detail_cache.clear()
        self._pending_commit_sha = None
        self.commit_list.delete(*self.commit_list.get_children())
        self.commit_summary.set(summary)
        self._set_text(self.commit_view, "")

    def _selected_commit_sha(self):
        selection = self.commit_list.selection()
        if not selection:
            return ""
        try:
            return self.source_commit_items[int(selection[0])]["sha"]
        except (ValueError, IndexError, KeyError):
            return ""

    def _commit_selected(self, _event=None):
        sha = self._selected_commit_sha()
        if not sha:
            return
        self._pending_commit_sha = None
        if sha in self._commit_detail_cache:
            self._set_text(self.commit_view, self._commit_detail_cache[sha])
        elif self.busy:
            self._pending_commit_sha = sha
            self._set_text(self.commit_view, "等待当前操作完成… / Waiting for the current operation…")
        else:
            self._load_commit_detail(sha)

    def _load_commit_detail(self, sha):
        if sha != self._selected_commit_sha() or not self.comparison:
            return
        if sha in self._commit_detail_cache:
            self._set_text(self.commit_view, self._commit_detail_cache[sha])
            return
        self._set_text(self.commit_view, "读取提交说明… / Loading commit message…")
        self._run_async("读取提交详情… / Loading commit details…",
                        lambda: self.backend.source_commit_detail(sha),
                        lambda result: self._commit_detail_loaded(sha, result),
                        on_error=lambda error: self._commit_detail_failed(sha, error))

    def _commit_detail_loaded(self, sha, result):
        message = result.get("message", "") or "（无提交说明 / No commit message）"
        if result.get("truncated"):
            message += "\n\n[提交说明超过长度限制，已截断 / Commit message truncated]"
        self._commit_detail_cache[sha] = message
        if sha == self._selected_commit_sha():
            self._set_text(self.commit_view, message)

    def _commit_detail_failed(self, sha, error):
        self.status.set(error.message)
        if sha == self._selected_commit_sha():
            self._set_text(self.commit_view, "读取提交说明失败 / Could not load commit message")

    def refresh_activity(self):
        self._run_async("读取本次运行日志… / Loading activity log…",
                        self.backend.activity, self._render_activity)

    def _render_activity(self, result):
        records = result.get("records", []) if isinstance(result, dict) else []
        self.activity_view.delete(*self.activity_view.get_children())
        if not records:
            self.activity_view.insert("", "end", iid="empty", values=(
                "—", "—", "—", "No activity yet / 暂无运行记录"))
            return
        for index, item in enumerate(records):
            outcome = item.get("outcome", "unknown")
            tag = outcome if outcome in ("ok", "warning", "error", "started", "skipped") else ""
            self.activity_view.insert(
                "", "end", iid=str(index),
                values=(item.get("time", ""), item.get("stage", ""), outcome,
                        item.get("detail", "")), tags=(tag,) if tag else ())
        rows = self.activity_view.get_children()
        if rows:
            self.activity_view.see(rows[-1])

    @staticmethod
    def _set_text(widget, value):
        widget.configure(state="normal")
        widget.delete("1.0", "end")
        widget.insert("1.0", value)
        widget.configure(state="disabled")

    def _render_file_tree(self):
        self.files.delete(*self.files.get_children())
        self.file_tree_files.clear()
        directories = {}
        totals = {}
        for index, item in enumerate(self.file_items):
            filename = item.get("filename", "")
            parts = filename.split("/")
            parent = ""
            for depth, part in enumerate(parts[:-1], 1):
                path = tuple(parts[:depth])
                if path not in directories:
                    iid = f"dir:{len(directories)}"
                    directories[path] = iid
                    totals[iid] = {"count": 0, "add": 0, "delete": 0,
                                   "add_known": True, "delete_known": True}
                    self.files.insert(parent, "end", iid=iid, text=(part or "(empty)") + "/", open=True)
                parent = directories[path]
                total = totals[parent]
                total["count"] += 1
                for field, key in (("additions", "add"), ("deletions", "delete")):
                    value = item.get(field)
                    if type(value) is int and value >= 0:
                        total[key] += value
                    else:
                        total[key + "_known"] = False
            iid = f"file:{index}"
            self.file_tree_files[iid] = index
            additions, deletions = item.get("additions"), item.get("deletions")
            self.files.insert(parent, "end", iid=iid, text=parts[-1] or filename or "(empty)",
                              values=("", additions if type(additions) is int and additions >= 0 else "?",
                                      deletions if type(deletions) is int and deletions >= 0 else "?"))
        for iid, total in totals.items():
            self.files.item(iid, values=(total["count"], total["add"] if total["add_known"] else "?",
                                         total["delete"] if total["delete_known"] else "?"))
        for parent in ("", *directories.values()):
            children = self.files.get_children(parent)
            ordered = sorted(children, key=lambda iid: (
                0 if iid in totals else 1, self.files.item(iid, "text").casefold(),
                self.files.item(iid, "text")))
            for position, iid in enumerate(ordered):
                self.files.move(iid, parent, position)

    def show_file(self, _event=None):
        selection = self.files.selection()
        if not selection:
            return
        index = self.file_tree_files.get(selection[0])
        if index is None:
            self._set_patch("请选择文件查看差异 / Select a file to view its patch.")
            return
        item = self.file_items[index]
        if item.get("patch_status") != "available" or not isinstance(item.get("patch"), str):
            status = item.get("patch_status", "unavailable")
            message = "Patch is oversized." if status == "oversized" else "GitHub did not provide a complete patch."
            self._set_patch(message)
            return
        self._set_patch(item["patch"])

    def _set_patch(self, text):
        self.patch.configure(state="normal")
        self.patch.delete("1.0", "end")
        self.patch.insert("1.0", text)
        for row, line in enumerate(text.splitlines(), 1):
            tag = "add" if line.startswith("+") else "del" if line.startswith("-") else "hunk" if line.startswith("@@") else None
            if tag:
                self.patch.tag_add(tag, f"{row}.0", f"{row}.end")
        self.patch.configure(state="disabled")

    def search_reviewers(self):
        if not self.repo_info or self.busy:
            return
        query = self.query.get().strip()
        if not query:
            self.status.set("请输入审核人搜索词 / Enter a reviewer search query")
            return
        self._run_async("搜索可分配审核人… / Searching assignable reviewers…",
                        lambda: self.backend.search_reviewers(query), self._reviewers_found)

    def _reviewers_found(self, result):
        self.reviewers = result.get("reviewers", [])
        self.special_reviewers.update(
            item["login"] for item in self.reviewers if item.get("kind") == "copilot")
        returned = {item["login"].casefold(): item["login"] for item in self.reviewers}
        canonical = []
        # Searches are additive within the current comparison; only a new
        # comparison/repository connection invalidates prior validation.
        for login in self.selected_reviewers:
            match = returned.get(login.casefold())
            if match:
                canonical.append(match)
                self.verified_reviewers.add(match)
            else:
                canonical.append(login)
        self.selected_reviewers = canonical
        self.reviewer_results.delete(0, "end")
        for item in self.reviewers:
            if item.get("kind") == "copilot":
                label = "GitHub Copilot code review / Copilot 代码审查"
            else:
                label = f"{item['login']} — {item['name']}" if item.get("name") else item["login"]
            self.reviewer_results.insert("end", label)
        self.status.set(f"找到 {len(self.reviewers)} 个可分配候选人 / {len(self.reviewers)} assignable candidates")
        self._render_selected_reviewers()
        self._update_controls()

    def add_reviewer(self):
        selection = self.reviewer_results.curselection()
        if not selection:
            return
        candidate = self.reviewers[selection[0]]
        login = candidate["login"]
        if login.casefold() not in {item.casefold() for item in self.selected_reviewers}:
            self.selected_reviewers.append(login)
        self.verified_reviewers.add(login)
        if candidate.get("kind") == "copilot":
            self.special_reviewers.add(login)
        self._render_selected_reviewers()
        self._update_controls()

    def remove_reviewer(self):
        selection = self.reviewer_selected.curselection()
        if not selection:
            return
        login = self.selected_reviewers.pop(selection[0])
        self.verified_reviewers.discard(login)
        self.special_reviewers.discard(login)
        self._render_selected_reviewers()
        self._update_controls()

    def _render_selected_reviewers(self):
        self.reviewer_selected.delete(0, "end")
        for login in self.selected_reviewers:
            if login in self.special_reviewers:
                label = "GitHub Copilot code review / Copilot 代码审查"
                marker = " · 特殊 reviewer / special reviewer"
                if login not in self.verified_reviewers:
                    marker += " · 未验证 / unverified"
            else:
                label = login
                marker = "" if login in self.verified_reviewers else " · 未验证 / unverified"
            self.reviewer_selected.insert("end", label + marker)

    def save_settings(self):
        if not self.repo_info:
            self.status.set("先连接本地仓库 / Connect a local repository first")
            return
        draft = {
            "repository": self.repo_info["repository"],
            "local_repository_path": self.workspace_path.get(),
            "base_branch": self._selected_remote_branch(self.base),
            "source_branch": self._selected_remote_branch(self.source),
            "title": self.title_var.get(),
            "body": self.body.get("1.0", "end-1c"),
            "reviewers": list(self.selected_reviewers),
        }
        self._run_async("保存本地 PR 设置（不含 token）… / Saving local PR settings (no token)…",
                        lambda: self.backend.save_settings(draft),
                        lambda _result: self.status.set("设置已保存；reviewer 下次加载时需重新验证 / Settings saved; reviewers will be revalidated next time"))

    def inspect(self):
        base, source = self._selected_remote_branch(self.base), self._selected_remote_branch(self.source)
        self._run_async("检查是否已有匹配的开放 PR… / Inspecting open PRs…",
                        lambda: self.backend.inspect(base, source), self._inspected)

    def _inspected(self, result):
        self.inspection = result
        if result.get("exists"):
            pr = result.get("pull_request") or {}
            self.result_url = pr.get("url", "")
            self.pr_result.configure(text=f"已有匹配的开放 PR #{pr.get('number')}：{pr.get('title', '')} / Existing matching open PR")
            self.pr_link.configure(text=self.result_url)
            self.status.set("发现匹配 PR；已禁用重复创建 / Matching PR found; duplicate creation disabled")
        else:
            self.result_url = ""
            self.pr_link.configure(text="")
            self.pr_result.configure(text="未发现匹配的开放 PR / No matching open PR found")
            self.status.set("可核对标题和正文后创建 / Review the title and description before creating")
        self._update_controls()

    def _pr_create_context(self):
        comparison = self.comparison or {}
        return (
            self.repo_info.get("repository") if self.repo_info else None,
            self._selected_remote_branch(self.base),
            self._selected_remote_branch(self.source),
            comparison.get("base_sha"), comparison.get("source_sha"),
            tuple(self.selected_reviewers),
        )

    def confirm_create(self):
        if not self._can_start_create():
            return
        unverified = [login for login in self.selected_reviewers if login not in self.verified_reviewers]
        if unverified:
            context = self._pr_create_context()
            selected = list(unverified)
            special = set(self.special_reviewers)

            def verify_selected_reviewers():
                verified = []
                for login in selected:
                    query = "copilot" if "copilot" in login.casefold() or login in special else login
                    result = self.backend.search_reviewers(query)
                    candidate = next((item for item in result.get("reviewers", [])
                                      if item.get("login", "").casefold() == login.casefold()), None)
                    if candidate is None:
                        raise DesktopBackendError(
                            "reviewer_validation_failed",
                            "A selected reviewer is no longer assignable; remove it or choose a current candidate.",
                        )
                    verified.append(candidate)
                return {"context": context, "reviewers": verified}

            self._run_async(
                "正在验证所选审核人… / Verifying selected reviewers…",
                verify_selected_reviewers,
                self._reviewers_verified_before_create,
                on_error=self._pr_create_failed,
            )
            return
        self._show_create_confirmation()

    def _reviewers_verified_before_create(self, result):
        if result.get("context") != self._pr_create_context():
            error = DesktopBackendError(
                "reviewer_validation_stale", "Branch or reviewer selection changed; verify again.")
            self._pr_create_failed(error)
            return
        canonical = {}
        for candidate in result.get("reviewers", []):
            login = candidate["login"]
            canonical[login.casefold()] = login
            self.verified_reviewers.add(login)
            if candidate.get("kind") == "copilot":
                self.special_reviewers.add(login)
        self.selected_reviewers = [canonical.get(login.casefold(), login)
                                   for login in self.selected_reviewers]
        self._render_selected_reviewers()
        self._update_controls()
        if self._can_create():
            self.status.set("审核人已验证；请在复核窗口确认 / Reviewers verified; confirm in the review dialog")
            self._show_create_confirmation()
        else:
            self.status.set(self._create_disabled_reason())

    def _pr_create_failed(self, error):
        self.pr_result.configure(
            text=f"PR 创建失败：{error.message} / Pull request failed: {error.message}")
        self.status.set(error.message)
        if error.code.startswith("github_") or error.code == "github_operation_timeout":
            self.inspection = None
        self._update_controls()
        messagebox.showerror(
            "PR 创建失败 / Pull request failed",
            error.message + ("\n请先到 GitHub 核实 PR 是否已创建，再检查或重试。"
                             if error.code == "github_write_uncertain" else ""),
            parent=self,
        )

    def _show_create_confirmation(self):
        if not self._can_create():
            return
        base, source = self._selected_remote_branch(self.base), self._selected_remote_branch(self.source)
        title = self.title_var.get().strip()
        body = self.body.get("1.0", "end-1c")
        reviewers = list(self.selected_reviewers)
        info = self.comparison
        dialog = tk.Toplevel(self)
        dialog.title("核对并确认 PR / Review and confirm PR")
        dialog.transient(self)
        dialog.grab_set()
        dialog.geometry("760x600")
        frame = ttk.Frame(dialog, padding=12)
        frame.pack(fill="both", expand=True)
        frame.columnconfigure(0, weight=1)
        frame.rowconfigure(1, weight=1)
        summary = (f"Repository: {self.repo_info['repository']}\nBase: origin/{base}\nSource: origin/{source}\n"
                   f"SHAs: {info['base_sha'][:7]}...{info['source_sha'][:7]}\n"
                   f"Reviewers: {', '.join('GitHub Copilot code review' if login in self.special_reviewers else login for login in reviewers) if reviewers else 'None'}\n\n"
                   f"Title: {title}\n\nBody:\n{body}")
        text = tk.Text(frame, wrap="word")
        text.grid(row=0, column=0, sticky="nsew")
        text.insert("1.0", summary)
        text.configure(state="disabled")
        bar = ttk.Frame(frame)
        bar.grid(row=2, column=0, sticky="e", pady=(10, 0))
        ttk.Button(bar, text="返回编辑 / Back", command=dialog.destroy).pack(side="right", padx=4)

        def confirm():
            dialog.destroy()
            self._run_async(
                "向 GitHub 提交一次 PR 创建请求… / Submitting one PR create request…",
                lambda: self.backend.create(base, source, title, body, reviewers, confirmed=True),
                self._created,
                on_error=self._pr_create_failed,
            )

        ttk.Button(bar, text="确认并创建 / Confirm and create", command=confirm,
                   style="Accent.TButton").pack(side="right", padx=4)

    def _created(self, result):
        if result.get("created"):
            pr = result.get("pull_request") or {}
            self.result_url = pr.get("url", "")
            copilot = result.get("copilot_review") or {}
            copilot_status = (
                "；Copilot review 已请求 / Copilot review requested"
                if copilot.get("confirmed") else
                "；Copilot review 未确认，请检查 PR / Copilot review not confirmed; inspect the PR"
                if copilot.get("requested") else "")
            self.pr_result.configure(text=f"PR 已创建 #{pr.get('number')} / Pull request created{copilot_status}")
            self.pr_link.configure(text=self.result_url)
            self.status.set("PR 已创建；审核人请求结果见返回状态 / PR created; reviewer outcome is in the result")
        elif result.get("existing"):
            pr = result["existing"]
            self.result_url = pr.get("url", "")
            self.pr_result.configure(text=f"创建前发现已有 PR #{pr.get('number')}，未重复创建 / Existing PR; no duplicate created")
            self.pr_link.configure(text=self.result_url)
            self.inspection = {"exists": True, "pull_request": pr}
            self.status.set("没有创建重复 PR / No duplicate PR was created")
        self._update_controls()

    def sign_out(self):
        self.backend.sign_out()
        self._clear_repository_state(keep_path=True)
        self.account.set("Not connected / 未连接")
        self.status.set("已断开；Git 凭据仍由本机 Git helper 管理 / Disconnected; Git helper storage is unchanged")

    def _invalidate_selection(self):
        self.comparison = None
        self.inspection = None
        self.files.delete(*self.files.get_children())
        self.file_items = []
        self.file_tree_files.clear()
        self._set_patch("Compare the new branch pair to view remote patches.")
        self._clear_commit_history("分支已变更，请点击比较 / Branch changed; press Compare")
        self.summary.set("分支选择已变更，请点击比较 / Branch selection changed; press Compare")
        self.verified_reviewers.clear()
        self._render_selected_reviewers()
        self.pr_result.configure(text="")
        self.pr_link.configure(text="")
        self.result_url = ""
        self._update_controls()

    def _clear_repository_state(self, *, keep_path=False):
        self.backend.sign_out()
        if not keep_path:
            self.origin_url.set("")
        self.repo_info = None
        self.remote_fresh = False
        self.tags_fresh = False
        self.tag_load_pending = False
        self.comparison = None
        self.inspection = None
        self.file_items = []
        self.file_tree_files.clear()
        self.remote_branches = []
        self.remote_branch_shas = {}
        self.branch_tag_data = []
        self.tag_rows.clear()
        self.tag_search.set("")
        self.tag_branch_search.set("")
        self.tag_suggestion_branches.clear()
        self.workflow_name.set("")
        self._tag_branch_default_active = True
        self.tag_list.delete("all")
        self.tag_result.configure(text="")
        self._reset_workflow_view()
        self.reviewers = []
        self.selected_reviewers = []
        self.verified_reviewers.clear()
        self.special_reviewers.clear()
        self.draft_context = None
        self.base.set("")
        self.source.set("")
        self.base_box.configure(values=())
        self.source_box.configure(values=())
        self.base_search_count.set("0")
        self.source_search_count.set("0")
        self.files.delete(*self.files.get_children())
        self._set_patch("Choose and connect a local repository.")
        self.summary.set("选择本地仓库并连接 / Choose and connect a local repository")
        self._clear_commit_history("Fetch origin and compare remote branches to view source commits.")
        self.reviewer_results.delete(0, "end")
        self.reviewer_selected.delete(0, "end")
        self.pr_result.configure(text="")
        self.pr_link.configure(text="")
        self.result_url = ""
        self.account.set("Not connected / 未连接")
        if not keep_path:
            self.repo_path.set("")
        self._update_controls()

    def _branch_input_changed(self, box):
        self._filter_branch_options()
        self._update_controls()
        if self.focus_get() is not box:
            return
        selected, text = ((self.base, self.base_search) if box is self.base_box else
                          (self.source, self.source_search))
        if text.get() == selected.get():
            self._hide_branch_suggestions()
        else:
            self._show_branch_suggestions(box)

    def _show_branch_suggestions(self, box):
        matches = box["values"]
        if not matches or not self.repo_info or self.busy or self.focus_get() is not box:
            self._hide_branch_suggestions()
            return
        self.branch_suggestion_box = box
        self.branch_suggestion_values.set(tuple(matches))
        self.branch_suggestions.selection_clear(0, "end")
        self.branch_suggestions.yview_moveto(0)
        self.branch_suggestions.configure(height=min(len(matches), 7))
        self.branch_suggestions.place(in_=box, rely=1, relwidth=1)
        self.branch_suggestions.lift()

    def _hide_branch_suggestions(self, _event=None):
        self.branch_suggestions.place_forget()
        self.branch_suggestion_box = None

    def _move_branch_suggestion(self, box, direction):
        if self.branch_suggestion_box is not box:
            return None  # Let Tk open the normal dropdown.
        current = self.branch_suggestions.curselection()
        last = self.branch_suggestions.size() - 1
        index = current[0] + direction if current else (0 if direction > 0 else last)
        index = min(max(index, 0), last)
        self.branch_suggestions.selection_clear(0, "end")
        self.branch_suggestions.selection_set(index)
        self.branch_suggestions.see(index)
        return "break"

    def _click_branch_suggestion(self, event):
        box = self.branch_suggestion_box
        if box is not None:
            index = self.branch_suggestions.nearest(event.y)
            self.branch_suggestions.selection_clear(0, "end")
            self.branch_suggestions.selection_set(index)
            self._accept_branch_input(box, self.base if box is self.base_box else self.source)
        return "break"

    def _branch_input_pending(self):
        return self.base_search.get() != self.base.get() or self.source_search.get() != self.source.get()

    def _accept_branch_input(self, box, selected):
        if not self.repo_info or self.busy:
            return "break"
        text = box.get().strip()
        matches = box["values"]
        exact = text if text.startswith("origin/") else f"origin/{text}"
        if self.branch_suggestion_box is box:
            highlighted = self.branch_suggestions.curselection()
            if highlighted:
                exact = self.branch_suggestions.get(highlighted[0])
        if exact not in matches:
            if not text or len(matches) != 1:
                self.status.set("请选择匹配的远程分支 / Select a matching remote branch")
                return "break"
            exact = matches[0]
        previous = selected.get()
        selected.set(exact)
        self._hide_branch_suggestions()
        if exact != previous:
            self._branch_selection_changed()
        return "break"

    def _cancel_branch_input(self, selected, text):
        text.set(selected.get())
        self._hide_branch_suggestions()
        return "break"

    def _filter_branch_options(self):
        def filter_values(query):
            term = query.strip().casefold()
            return [f"origin/{name}" for name in self.remote_branches
                    if not term or term in name.casefold() or term in f"origin/{name}".casefold()]

        base_matches = filter_values("" if self.base_search.get() == self.base.get() else self.base_search.get())
        source_matches = filter_values("" if self.source_search.get() == self.source.get() else self.source_search.get())
        self.base_box.configure(values=base_matches)
        self.source_box.configure(values=source_matches)
        total = len(self.remote_branches)
        self.base_search_count.set(f"{len(base_matches)}/{total}")
        self.source_search_count.set(f"{len(source_matches)}/{total}")

    @staticmethod
    def _selected_remote_branch(variable):
        value = variable.get()
        return value[len("origin/"):] if value.startswith("origin/") else ""

    def _initialize_workflow_sash(self, _event=None):
        if self._workflow_sash_initialized:
            return
        width = self.workflow_panes.winfo_width()
        if width < 240:
            return
        try:
            self.workflow_panes.sashpos(0, int(width * 0.58))
            self._workflow_sash_initialized = True
        except tk.TclError:
            pass

    def _initialize_commit_sash(self, _event=None):
        if self._commit_sash_initialized:
            return
        height = self.commit_panes.winfo_height()
        if height < 80:
            return
        try:
            self.commit_panes.sashpos(0, int(height * 0.55))
            self._commit_sash_initialized = True
        except tk.TclError:
            pass

    def _pr_content_configured(self, _event=None):
        try:
            self.pr_canvas.configure(scrollregion=self.pr_canvas.bbox("all"))
        except tk.TclError:
            pass

    def _pr_canvas_configured(self, event):
        try:
            self.pr_canvas.itemconfigure(self._pr_canvas_window, width=event.width)
        except tk.TclError:
            pass

    def _pr_mousewheel(self, event):
        self.pr_canvas.yview_scroll(-int(event.delta / 120) * 3, "units")
        return "break"

    def _can_start_create(self):
        return bool(self.repo_info and self.comparison and self.comparison.get("complete")
                    and isinstance(self.comparison.get("ahead_by"), int)
                    and self.comparison["ahead_by"] > 0 and self.inspection
                    and not self.inspection.get("exists") and self.title_var.get().strip()
                    and not self.busy and not self._branch_input_pending())

    def _can_create(self):
        return bool(self._can_start_create()
                    and all(login in self.verified_reviewers for login in self.selected_reviewers))

    def _create_disabled_reason(self):
        if self.busy:
            return "正在执行其他操作，请稍候 / Another operation is in progress; wait for it to finish."
        if not self.repo_info:
            return "请先连接仓库 / Connect a repository first."
        if self._branch_input_pending():
            return "请先确认分支，或按 Esc 取消筛选 / Select a branch or press Esc to cancel filtering."
        if not self.comparison:
            return "请先比较 Base 和 Source / Compare Base and Source first."
        if not self.comparison.get("complete"):
            return "比较结果不完整，暂不能创建 PR / Comparison is incomplete; PR creation is disabled."
        ahead_by = self.comparison.get("ahead_by")
        if not isinstance(ahead_by, int) or ahead_by <= 0:
            return "Source 没有领先提交 / Source has no commits ahead of Base."
        if not self.inspection:
            return "请先检查是否已有开放 PR / Inspect for an existing open PR first."
        if self.inspection.get("exists"):
            return "已有匹配的开放 PR，不能重复创建 / A matching open PR already exists."
        if not self.title_var.get().strip():
            return "请填写 PR 标题 / Enter a PR title."
        if any(login not in self.verified_reviewers for login in self.selected_reviewers):
            return ("点击创建按钮后会自动验证审核人 / Click Create to verify selected reviewers, "
                    "then review the confirmation.")
        return "条件已满足；仍须在确认窗口检查并确认 / Ready; review and confirm before creating."

    def _update_controls(self):
        state = "disabled" if self.busy else "normal"
        self.browse_button.configure(state=state)
        self.repo_tree.configure(selectmode="none" if self.busy else "browse")
        self.connect_button.configure(state="normal" if self.repo_path.get() and not self.busy else "disabled")
        self.token_button.configure(state="normal" if self.repo_path.get() and not self.busy else "disabled")
        self.sign_out_button.configure(state="normal" if self.repo_info and not self.busy else "disabled")
        search_state = "normal" if self.repo_info and not self.busy else "disabled"
        self.base_box.configure(state=search_state)
        self.source_box.configure(state=search_state)
        if search_state == "disabled":
            self._hide_branch_suggestions()
        branch_input_pending = self._branch_input_pending()
        base = self._selected_remote_branch(self.base)
        source = self._selected_remote_branch(self.source)
        self.compare_button.configure(
            state="normal" if self.repo_info and self.remote_fresh and not self.busy
            and not branch_input_pending and base and source and base != source and base in self.remote_branches
            and source in self.remote_branches else "disabled")
        self.reviewer_search_button.configure(state=search_state)
        self.reviewer_add_button.configure(state="normal" if self.reviewers and not self.busy else "disabled")
        self.reviewer_remove_button.configure(state="normal" if self.selected_reviewers and not self.busy else "disabled")
        self.save_button.configure(state="normal" if self.repo_info and not self.busy and not branch_input_pending else "disabled")
        self.fetch_button.configure(state="normal" if self.repo_info and not self.busy else "disabled")
        self.tag_refresh_button.configure(state="normal" if self.repo_info and not self.busy else "disabled")
        tag_search_state = "normal" if self.repo_info and self.tags_fresh and not self.busy else "disabled"
        self.tag_branch_search_entry.configure(state=tag_search_state)
        self.tag_search_entry.configure(state=tag_search_state)
        self.tag_related_checkbox.configure(
            state="normal" if tag_search_state == "normal" and self.tag_search.get().strip() else "disabled")
        workflow_ready = bool(self.repo_info and not self.busy)
        self.workflow_refresh_button.configure(state="normal" if workflow_ready else "disabled")
        self.workflow_more_button.configure(
            state="normal" if workflow_ready and self.workflow_loaded and self.workflow_has_more else "disabled")
        self.workflow_name_entry.configure(state="readonly" if workflow_ready else "disabled")
        self.workflow_environment_box.configure(state="readonly" if self.repo_info else "disabled")
        self.workflow_status_box.configure(
            state="readonly" if self.repo_info and self._workflow_environment is not None else "disabled")
        _, selected_row = self._workflow_visible_selection()
        self.workflow_open_button.configure(state="normal" if workflow_ready and selected_row else "disabled")
        self.workflow_related_checkbox.configure(
            state="normal" if workflow_ready and selected_row
            and (selected_row.get("branches") or {}).get("related_count", 0) else "disabled")
        can_inspect = bool(self.comparison and self.comparison.get("complete") and not self.busy and not branch_input_pending)
        self.inspect_button.configure(state="normal" if can_inspect else "disabled")
        can_start_create = self._can_start_create()
        self.create_button.configure(state="normal" if can_start_create else "disabled")
        self.create_hint.configure(text=self._create_disabled_reason())

    def _run_async(self, message, operation, callback, *, on_error=None, update_status=True):
        if self.busy:
            return
        self.busy = True
        if update_status:
            self.status.set(message)
        self._update_controls()

        def worker():
            try:
                result = operation()
                self.events.put((callback, result, None, on_error))
            except DesktopBackendError as error:
                self.events.put((callback, None, error, on_error))
            except Exception:
                error = DesktopBackendError("internal_error", "The operation failed unexpectedly. Check the sanitized activity log.")
                self.events.put((callback, None, error, on_error))

        threading.Thread(target=worker, daemon=True).start()

    def _drain_events(self):
        self._drain_after_id = None
        try:
            while True:
                callback, result, error, on_error = self.events.get_nowait()
                self.busy = False
                if error:
                    if on_error:
                        on_error(error)
                    else:
                        self.status.set(error.message)
                else:
                    callback(result)
                if not self.busy:
                    try:
                        self._render_activity(self.backend.activity())
                    except DesktopBackendError:
                        pass
                self._update_controls()
        except queue.Empty:
            pass
        if not self.busy and self._pending_commit_sha:
            sha, self._pending_commit_sha = self._pending_commit_sha, None
            self._load_commit_detail(sha)
        if (not self.busy and self.tag_load_pending and self._tag_tab_is_selected()):
            self.load_branch_tags()
        if (not self.busy and self.workflow_load_pending
                and self.notebook.select() == str(self.workflow_tab)):
            self.load_workflow_tags(reset=True, update_status=False)
        if not self.busy and self._pending_workflow_approval_row is not None:
            row, self._pending_workflow_approval_row = self._pending_workflow_approval_row, None
            _, current = self._workflow_visible_selection()
            if current is row and row.get("approval_state", "not_loaded") == "not_loaded":
                self._queue_workflow_approvals(row)
        try:
            self._drain_after_id = self.after(80, self._drain_events)
        except tk.TclError:
            self._drain_after_id = None

    def destroy(self):
        for attribute in ("_drain_after_id", "_restore_after_id",
                          "_tag_resize_after_id", "_environment_check_after_id"):
            after_id = getattr(self, attribute, None)
            if after_id:
                try:
                    self.after_cancel(after_id)
                except tk.TclError:
                    pass
                setattr(self, attribute, None)
        super().destroy()

    def _close(self):
        self.backend.sign_out()
        close = getattr(self.backend, "close", None)
        if callable(close):
            close()
        self.destroy()


def main():
    DesktopApp().mainloop()


if __name__ == "__main__":
    main()
