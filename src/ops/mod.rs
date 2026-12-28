use serde::{Deserialize, Serialize};

use crate::{
    Res,
    app::{App, State},
    finder::Choice,
    item_data::{ItemData, Ref, Rev},
    menu::Menu,
    rebase_todo::TodoAction,
    screen::Screen,
    term::Term,
};
use std::{borrow::Cow, fmt::Display, rc::Rc};

/// Open a finder asking `prompt` for a revision: one of the repository's branches and tags,
/// `default` first and the checked-out branch left out, or one typed; `chosen` is done with it.
pub(crate) fn choose_rev(
    app: &mut App,
    term: &mut Term,
    prompt: &str,
    default: Option<Rev>,
    chosen: crate::finder::Chosen,
) -> Res<()> {
    let repo = app.state.repo()?;
    let choices = ref_choices(
        &crate::git::branches_tags(&repo)?,
        crate::git::head_ref(&repo)?.as_ref(),
        default.as_ref(),
    );
    crate::finder::choose(app, term, prompt, choices, true, chosen)
}

/// `refs`, tags shown with `tag: `, `default` first, without `exclude`.
fn ref_choices(refs: &[Ref], exclude: Option<&Ref>, default: Option<&Rev>) -> Vec<Choice> {
    let choice = |r: &Ref| match r {
        Ref::Tag(name) => Choice::new(format!("tag: {name}"), r.to_full_refname()),
        _ => Choice::new(r.shorthand(), r.shorthand()),
    };
    let default_choice = default.map(|default| match default {
        Rev::Ref(r) => choice(r),
        Rev::Commit(c) => Choice::new(c.clone(), c.clone()),
    });
    default_choice
        .into_iter()
        .chain(
            refs.iter()
                .filter(|r| {
                    exclude.is_none_or(|e| e != *r)
                        && default.is_none_or(|d| match d {
                            Rev::Ref(d) => d != *r,
                            _ => true,
                        })
                })
                .map(choice),
        )
        .collect()
}

pub(crate) mod apply;
pub(crate) mod blame;
pub(crate) mod branch;
pub(crate) mod cherry_pick;
pub(crate) mod command;
pub(crate) mod commit;
pub(crate) mod copy_hash;
pub(crate) mod discard;
pub(crate) mod editor;
pub(crate) mod fetch;
pub(crate) mod image;
pub(crate) mod log;
pub(crate) mod merge;
pub(crate) mod pr;
pub(crate) mod pull;
pub(crate) mod push;
pub(crate) mod rebase;
pub(crate) mod rebase_todo;
pub(crate) mod remote;
pub(crate) mod reset;
pub(crate) mod reverse;
pub(crate) mod revert;
pub(crate) mod search;
pub(crate) mod show;
pub(crate) mod show_bindings;
pub(crate) mod show_refs;
pub(crate) mod stage;
pub(crate) mod stash;
pub(crate) mod status;
pub(crate) mod unstage;

pub(crate) type Action = Rc<dyn FnMut(&mut App, &mut Term) -> Res<()>>;

/// Whether `target` is a part of a file's diff that is a combined diff, which
/// `git apply` cannot apply. `whole_file` includes the file itself.
pub(crate) fn is_patch_of_merge_conflict(target: &ItemData, whole_file: bool) -> bool {
    match target {
        ItemData::Delta { diff, file_i, .. } => whole_file && diff.is_combined(*file_i),
        ItemData::Hunk { diff, file_i, .. } | ItemData::HunkLine { diff, file_i, .. } => {
            diff.is_combined(*file_i)
        }
        _ => false,
    }
}

/// The action for an op that would apply a patch of a merge conflict.
pub(crate) fn refuse_patch_of_merge_conflict() -> Action {
    Rc::new(|_, _| Err(crate::error::Error::PatchOfMergeConflict))
}

/// Whether `target` is in a patch whose paths have no `a/` and `b/` prefixes.
pub(crate) fn is_patch_without_prefixes(target: &ItemData) -> bool {
    match target {
        ItemData::Delta { diff, file_i, .. }
        | ItemData::Hunk { diff, file_i, .. }
        | ItemData::HunkLine { diff, file_i, .. } => diff.lacks_prefixes(*file_i),
        _ => false,
    }
}

/// The action for an op that would apply a patch without prefixes.
pub(crate) fn refuse_patch_without_prefixes() -> Action {
    Rc::new(|_, _| Err(crate::error::Error::PatchWithoutPrefixes))
}

#[derive(Clone, PartialOrd, Ord, PartialEq, Eq, Debug, Serialize, Deserialize, strum::AsRefStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub(crate) enum Op {
    AddRemote,
    Checkout,
    CheckoutNewBranch,
    Spinoff,
    Delete,
    Commit,
    CommitAmend,
    CommitExtend,
    FetchAll,
    FetchPushRemote,
    FetchUpstream,
    FetchElsewhere,
    LogCurrent,
    PullFromPushRemote,
    PullFromUpstream,
    PullFromElsewhere,
    PushToPushRemote,
    PushToUpstream,
    PushToElsewhere,
    PrCurrent,
    PrOpenOnGithub,
    PrSync,
    PrThreads,
    PrToggleWalkthrough,
    ToggleViewed,
    ToggleLocalOnly,
    ShowOnGithub,
    WriteComment,
    WriteCommentWithLineText,
    EditComment,
    CommentSubmit,
    CommentNewline,
    CommentSubmitAndMessage,
    MessageAgent,
    CancelAgent,
    OpenFile,
    RebaseAbort,
    RebaseContinue,
    RebaseElsewhere,
    RemoveRemote,
    Rename,
    RenameRemote,
    ShowRefs,
    ShowBindings,
    DescribeKey,
    Status,
    Stash,
    StashApply,
    StashIndex,
    StashWorktree,
    StashKeepIndex,
    StashPop,
    StashDrop,
    CommitFixup,
    CommitInstantFixup,
    LogOther,
    RebaseAutosquash,
    RebaseInteractive,
    RebaseTodoMoveUp,
    RebaseTodoMoveDown,
    RebaseTodoPick,
    RebaseTodoReword,
    RebaseTodoEdit,
    RebaseTodoSquash,
    RebaseTodoFixup,
    RebaseTodoDrop,
    RebaseTodoStart,
    RendererFeatures,
    RendererThemes,
    SelectCommit,
    ToggleMenu,
    ResetSoft,
    ResetMixed,
    ResetHard,
    RevertAbort,
    RevertContinue,
    RevertCommit,
    CherryPickAbort,
    CherryPickContinue,
    CherryPick,
    Merge,
    MergeAbort,
    MergeContinue,

    Stage,
    Unstage,
    ToggleStage,
    Show,
    ShowOrUnfold,
    ShowInAltEditor,
    Discard,
    Apply,
    Reverse,
    CopyHash,
    DiffToHead,
    ToggleImage,
    ImageLarger,
    ImageSmaller,
    Blame,

    ToggleSection,
    ToggleAllSections,
    DiffContext,
    WiderDiffContext,
    NarrowerDiffContext,
    EditGitCommand,
    FilePatterns,
    HideFile,
    MoveUpLine,
    MoveDownLine,
    MoveUp,
    MoveDown,
    ExtendSelectionUp,
    ExtendSelectionDown,
    MovePrevSection,
    MoveNextSection,
    MoveParentSection,
    MoveTop,
    MoveBottom,
    HalfPageUp,
    HalfPageDown,
    FullPageUp,
    FullPageDown,
    ScrollViewUp,
    ScrollViewDown,

    Search,
    SearchBackward,
    SearchNext,
    SearchPrevious,
    SearchRepo,
    SearchRgi,
    CommandPalette,

    Refresh,
    Suspend,
    Quit,
    FoldOrBack,

    #[serde(untagged)]
    OpenMenu(Menu),
    #[serde(untagged)]
    ToggleArg(String),
    #[serde(untagged)]
    MoveToScreenLine(usize),
}

impl Op {
    /// The op's name in config, as in `root.move_down`.
    pub(crate) fn config_name(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Op::OpenMenu(menu) => menu.as_ref().into(),
            Op::ToggleArg(arg) => arg.as_str().into(),
            op => op.as_ref().into(),
        }
    }

    /// What the spinner says while the op takes long enough to show it: what it is doing, as it
    /// is already happening.
    pub(crate) fn doing(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Op::AddRemote => "Adding a remote",
            Op::Checkout => "Checking out a branch",
            Op::CheckoutNewBranch => "Creating a branch and checking it out",
            Op::Spinoff => "Moving the commits not on the upstream to a new branch",
            Op::Delete => "Deleting a branch",
            Op::Commit => "Committing",
            Op::CommitAmend => "Amending the last commit",
            Op::CommitExtend => "Adding what is staged to the last commit",
            Op::CommitFixup => "Committing a fixup",
            Op::CommitInstantFixup => "Fixing up a commit, and rebasing",
            Op::FetchAll => "Fetching from all remotes",
            Op::FetchPushRemote => "Fetching from the push remote",
            Op::FetchUpstream => "Fetching from the upstream",
            Op::FetchElsewhere => "Fetching",
            Op::LogCurrent => "Showing the log of the current branch",
            Op::LogOther => "Showing a log",
            Op::PullFromPushRemote => "Pulling from the push remote",
            Op::PullFromUpstream => "Pulling from the upstream",
            Op::PullFromElsewhere => "Pulling",
            Op::PushToPushRemote => "Pushing to the push remote",
            Op::PushToUpstream => "Pushing to the upstream",
            Op::PushToElsewhere => "Pushing",
            Op::PrCurrent => "Opening the review",
            Op::PrOpenOnGithub => "Opening GitHub",
            Op::PrSync => "Syncing with GitHub",
            Op::PrThreads => "Showing the review's threads",
            Op::PrToggleWalkthrough => "Switching walkthrough view",
            Op::ToggleViewed => "Setting the Viewed checkbox on GitHub",
            Op::ToggleLocalOnly => "Moving the comment",
            Op::ShowOnGithub => "Opening GitHub",
            Op::WriteComment | Op::WriteCommentWithLineText => "Writing a comment",
            Op::EditComment => "Editing your comment",
            Op::CommentSubmit => "Saving comment",
            Op::CommentNewline => "Inserting newline",
            Op::CommentSubmitAndMessage => "Saving comment and messaging agent",
            Op::OpenFile => "Opening the file",
            Op::MessageAgent => "Sending an agent a message",
            Op::CancelAgent => "Cancelling the agent",
            Op::RebaseAbort => "Aborting the rebase",
            Op::RebaseContinue => "Continuing the rebase",
            Op::RebaseElsewhere => "Rebasing",
            Op::RebaseAutosquash => "Rebasing with fixup commits squashed in",
            Op::RebaseInteractive => "Rebasing interactively",
            Op::RemoveRemote => "Removing a remote",
            Op::Rename => "Renaming a branch",
            Op::RenameRemote => "Renaming a remote",
            Op::ShowRefs => "Listing branches and tags",
            Op::ShowBindings => "Listing the key bindings",
            Op::DescribeKey => "Describing a key",
            Op::Status => "Showing the status",
            Op::Stash => "Stashing the index and worktree",
            Op::StashApply => "Applying a stash",
            Op::StashIndex => "Stashing the index",
            Op::StashWorktree => "Stashing the worktree",
            Op::StashKeepIndex => "Stashing the index and worktree, keeping the index",
            Op::StashPop => "Popping a stash",
            Op::StashDrop => "Dropping a stash",
            Op::RebaseTodoMoveUp => "Moving the commit up",
            Op::RebaseTodoMoveDown => "Moving the commit down",
            Op::RebaseTodoPick => "Picking",
            Op::RebaseTodoReword => "Rewording",
            Op::RebaseTodoEdit => "Editing",
            Op::RebaseTodoSquash => "Squashing",
            Op::RebaseTodoFixup => "Fixing up",
            Op::RebaseTodoDrop => "Dropping",
            Op::RebaseTodoStart => "Starting the rebase",
            Op::RendererFeatures => "Listing delta features, shell commands and views",
            Op::RendererThemes => "Changing delta's theme",
            Op::SelectCommit => "Choosing the commit",
            Op::ToggleMenu => "Showing or hiding the keys",
            Op::ResetSoft | Op::ResetMixed | Op::ResetHard => "Resetting",
            Op::RevertAbort => "Aborting the revert",
            Op::RevertContinue => "Continuing the revert",
            Op::RevertCommit => "Reverting the commit",
            Op::CherryPickAbort => "Aborting the cherry-pick",
            Op::CherryPickContinue => "Continuing the cherry-pick",
            Op::CherryPick => "Cherry-picking the commit",
            Op::Merge => "Merging",
            Op::MergeAbort => "Aborting the merge",
            Op::MergeContinue => "Continuing the merge",
            Op::Stage => "Staging",
            Op::Unstage => "Unstaging",
            Op::ToggleStage => "Toggling stage",
            Op::Show | Op::ShowOrUnfold | Op::ShowInAltEditor => "Opening",
            Op::Discard => "Discarding",
            Op::Apply => "Applying",
            Op::Reverse => "Reversing",
            Op::CopyHash => "Copying the commit's hash",
            Op::DiffToHead => "Diffing",
            Op::ToggleImage => "Rendering the code block",
            Op::ImageLarger | Op::ImageSmaller => "Resizing the image",
            Op::Blame => "Blaming the file",
            Op::ToggleSection | Op::ToggleAllSections => "Folding or unfolding",
            Op::DiffContext | Op::WiderDiffContext | Op::NarrowerDiffContext => {
                "Changing the diff context"
            }
            Op::EditGitCommand => "Editing the git command",
            Op::FilePatterns => "Setting which files to show",
            Op::HideFile => "Hiding the file",
            Op::MoveUpLine
            | Op::MoveDownLine
            | Op::MoveUp
            | Op::MoveDown
            | Op::MovePrevSection
            | Op::MoveNextSection
            | Op::MoveParentSection
            | Op::MoveTop
            | Op::MoveBottom
            | Op::HalfPageUp
            | Op::HalfPageDown
            | Op::FullPageUp
            | Op::FullPageDown
            | Op::MoveToScreenLine(_) => "Moving",
            Op::ExtendSelectionUp | Op::ExtendSelectionDown => "Selecting lines",
            Op::ScrollViewUp | Op::ScrollViewDown => "Scrolling",
            Op::Search | Op::SearchBackward | Op::SearchNext | Op::SearchPrevious => "Searching",
            Op::SearchRepo => "Opening search",
            Op::SearchRgi => "Searching repository",
            Op::CommandPalette => "Listing keys",
            Op::Refresh => "Refreshing",
            Op::Suspend => "Suspending",
            Op::Quit | Op::FoldOrBack => "Going back",
            Op::OpenMenu(Menu::Help) => "Showing help",
            Op::OpenMenu(menu) => {
                return format!("Opening the {} menu", menu.to_string().to_lowercase()).into();
            }
            Op::ToggleArg(arg) => return format!("Turning {arg} on or off").into(),
        }
        .into()
    }

    /// What the op does, for the list of bindings.
    pub(crate) fn description(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Op::AddRemote => "Add a remote",
            Op::Checkout => "Check out a branch",
            Op::CheckoutNewBranch => "Create a branch and check it out",
            Op::Spinoff => "Move the commits not on the upstream to a new branch",
            Op::Delete => "Delete a branch",
            Op::Commit => "Commit",
            Op::CommitAmend => "Amend the last commit",
            Op::CommitExtend => "Add what is staged to the last commit, keeping its message",
            Op::CommitFixup => "Commit what is staged as a fixup of a commit chosen from the log",
            Op::CommitInstantFixup => {
                "Fix up a commit chosen from the log with what is staged, and rebase"
            }
            Op::FetchAll => "Fetch from all remotes",
            Op::FetchPushRemote => "Fetch from the push remote",
            Op::FetchUpstream => "Fetch from the upstream",
            Op::FetchElsewhere => "Fetch from a remote you choose",
            Op::LogCurrent => "Log of the current branch",
            Op::LogOther => "Log of a branch or commit you choose",
            Op::PullFromPushRemote => "Pull from the push remote",
            Op::PullFromUpstream => "Pull from the upstream",
            Op::PullFromElsewhere => "Pull from a branch you choose",
            Op::PushToPushRemote => "Push to the push remote",
            Op::PushToUpstream => "Push to the upstream",
            Op::PushToElsewhere => "Push to a branch you choose",
            Op::PrCurrent => "Open a review of the commit/range under the cursor, or the current branch",
            Op::PrOpenOnGithub => "Open the PR on GitHub",
            Op::PrSync => {
                "Sync this review with GitHub: offer to push or pull if needed, post your draft comments, and fetch its reviews"
            }
            Op::PrThreads => "Show the review's threads, narrowed as you type, and go to one",
            Op::PrToggleWalkthrough => "Toggle between the review's walkthrough and standard diff",
            Op::ToggleViewed => "Tick or untick the PR file's Viewed checkbox on GitHub",
            Op::ToggleLocalOnly => {
                "Move the comment between your draft review, which sync posts, and local-only"
            }
            Op::ShowOnGithub => "Open the PR file, hunk, line or comment on GitHub, to comment there",
            Op::WriteComment => "Write a comment, or a reply to the thread",
            Op::WriteCommentWithLineText => "Write a comment on the line, starting with its text",
            Op::EditComment => "Edit your comment",
            Op::CommentSubmit => "Save the comment being edited",
            Op::CommentNewline => "Insert a newline in the comment being edited",
            Op::CommentSubmitAndMessage => {
                "Save the comment being edited and ask the agent to respond to its thread"
            }
            Op::OpenFile => {
                "Open the file under the cursor whole, as committed, to comment on for an agent, \
                 or else pick one"
            }
            Op::MessageAgent => {
                "Send an agent a message about the thread or the review"
            }
            Op::CancelAgent => {
                "Cancel a running send-message-command for the thread or review"
            }
            Op::RebaseAbort => "Abort the rebase",
            Op::RebaseContinue => "Continue the rebase",
            Op::RebaseElsewhere => "Rebase onto a branch or commit you choose",
            Op::RebaseAutosquash => "Rebase from the commit under the cursor, squashing in fixup commits",
            Op::RebaseInteractive => "Rebase interactively from the commit under the cursor",
            Op::RemoveRemote => "Remove a remote",
            Op::Rename => "Rename a branch",
            Op::RenameRemote => "Rename a remote",
            Op::ShowRefs => "List branches and tags",
            Op::ShowBindings => "List every key binding",
            Op::DescribeKey => "Say what the next key pressed does here",
            Op::Status => "Status view, from any view",
            Op::Stash => "Stash the index and worktree",
            Op::StashApply => "Apply a stash",
            Op::StashIndex => "Stash the index",
            Op::StashWorktree => "Stash the worktree",
            Op::StashKeepIndex => "Stash the index and worktree, keeping the index",
            Op::StashPop => "Pop a stash",
            Op::StashDrop => "Drop a stash",
            Op::RebaseTodoMoveUp => "Move the commit up",
            Op::RebaseTodoMoveDown => "Move the commit down",
            Op::RebaseTodoPick => "Pick",
            Op::RebaseTodoReword => "Reword",
            Op::RebaseTodoEdit => "Edit",
            Op::RebaseTodoSquash => "Squash",
            Op::RebaseTodoFixup => "Fixup",
            Op::RebaseTodoDrop => "Drop",
            Op::RebaseTodoStart => "Start the rebase",
            Op::RendererFeatures => "List delta features, shell commands and views, and set their keys",
            Op::RendererThemes => "Step through delta's themes",
            Op::SelectCommit => "Choose the commit under the cursor",
            Op::ToggleMenu => "Show or hide the keys",
            Op::ResetSoft => "Reset to a commit, keeping the index and worktree",
            Op::ResetMixed => "Reset to a commit, keeping the worktree",
            Op::ResetHard => "Reset to a commit, with the index and worktree",
            Op::RevertAbort => "Abort the revert",
            Op::RevertContinue => "Continue the revert",
            Op::RevertCommit => "Revert the commit under the cursor",
            Op::CherryPickAbort => "Abort the cherry-pick",
            Op::CherryPickContinue => "Continue the cherry-pick",
            Op::CherryPick => "Cherry-pick the commit under the cursor",
            Op::Merge => "Merge a branch you choose",
            Op::MergeAbort => "Abort the merge",
            Op::MergeContinue => "Continue the merge",
            Op::Stage => "Stage the file, hunk or line",
            Op::Unstage => "Unstage the file, hunk or line",
            Op::ToggleStage => "Stage or unstage the file, hunk or line",
            Op::Show => {
                "Open the commit, branch, tag, stash or blame line; open a file, hunk or line in your editor"
            }
            Op::ShowOrUnfold => {
                "Open the commit, branch, tag, stash or blame line; unfold a folded file or hunk"
            }
            Op::ShowInAltEditor => "Open the file, hunk or line in delta.alt-editor",
            Op::Discard => "Discard the file, hunk or line",
            Op::Apply => "Apply the file, hunk or line",
            Op::Reverse => "Reverse the file, hunk or line",
            Op::CopyHash => "Copy the commit's hash",
            Op::DiffToHead => "Diff from the commit under the cursor to HEAD",
            Op::ToggleImage => "Draw a code block as an image, or as code",
            Op::ImageLarger => "Make the image larger",
            Op::ImageSmaller => "Make the image smaller",
            Op::Blame => "Blame the file of the diff line under the cursor",
            Op::ToggleSection => "Fold or unfold",
            Op::ToggleAllSections => "Fold every file; again, unfold everything",
            Op::DiffContext => "Set the diff context",
            Op::WiderDiffContext => "Wider diff context",
            Op::NarrowerDiffContext => "Narrower diff context",
            Op::EditGitCommand => "Edit the git command",
            Op::FilePatterns => "Set which files to show",
            Op::HideFile => "Hide the file under the cursor",
            Op::MoveUpLine => "Up a line, through a diff's lines too",
            Op::MoveDownLine => "Down a line, through a diff's lines too",
            Op::MoveUp => "Up, stopping only at file headers, hunk headers and commits",
            Op::MoveDown => "Down, stopping only at file headers, hunk headers and commits",
            Op::ExtendSelectionUp => "Select lines in a hunk, upwards",
            Op::ExtendSelectionDown => "Select lines in a hunk, downwards",
            Op::MovePrevSection => "Previous section at the same level",
            Op::MoveNextSection => "Next section at the same level",
            Op::MoveParentSection => "The file or commit containing the cursor",
            Op::MoveTop => "Top",
            Op::MoveBottom => "Bottom",
            Op::HalfPageUp => "Half page up",
            Op::HalfPageDown => "Half page down",
            Op::FullPageUp => "Page up",
            Op::FullPageDown => "Page down",
            Op::ScrollViewUp => "Scroll up without moving the cursor",
            Op::ScrollViewDown => "Scroll down without moving the cursor",
            Op::Search => "Search",
            Op::SearchRepo => "Search the repository with a grep command",
            Op::SearchRgi => "Search repository with rgi",
            Op::CommandPalette => "List every key with what it does, and do what one does",
            Op::SearchBackward => "Search backward",
            Op::SearchNext => "Next match",
            Op::SearchPrevious => "Previous match",
            Op::Refresh => "Refresh",
            Op::Suspend => "Suspend; fg resumes",
            Op::Quit => "Close the menu; otherwise go back, or on the first screen quit",
            Op::FoldOrBack => "Fold what you unfolded on this screen, if the cursor is in it; otherwise go back",
            Op::OpenMenu(Menu::Help) => "Help",
            Op::OpenMenu(menu) => {
                return format!("Open the {} menu", menu.to_string().to_lowercase()).into();
            }
            Op::ToggleArg(arg) => return format!("Turn {arg} on or off").into(),
            Op::MoveToScreenLine(_) => "Move to a screen line",
        }
        .into()
    }

    /// What a menu calls the op on the selected item.
    pub(crate) fn label(&self, state: &State) -> Cow<'static, str> {
        let screen = state.screens.last().unwrap();
        let target = &screen.get_selected_item().data;
        match self {
            Op::AddRemote => "add remote",
            Op::Checkout => "Checkout branch/revision",
            Op::CheckoutNewBranch => "Checkout new branch",
            Op::Spinoff => "Spinoff branch",
            Op::Delete => "Delete branch",
            Op::Commit => "Commit",
            Op::CommitAmend => "amend",
            Op::CommitExtend => "extend",
            Op::CommitFixup => "fixup",
            Op::CommitInstantFixup => "instant fixup",
            Op::FetchAll => "from all remotes",
            Op::FetchPushRemote => return fetch::push_remote_label(state).into(),
            Op::FetchUpstream => return fetch::upstream_label(state).into(),
            Op::FetchElsewhere => "from elsewhere",
            Op::LogCurrent => "current",
            Op::LogOther => "other",
            Op::PullFromPushRemote => return pull::push_remote_label(state).into(),
            Op::PullFromUpstream => return pull::upstream_label(state).into(),
            Op::PullFromElsewhere => "from elsewhere",
            Op::PushToPushRemote => return push::push_remote_label(state).into(),
            Op::PushToUpstream => return push::upstream_label(state).into(),
            Op::PushToElsewhere => "to elsewhere",
            Op::PrCurrent => "review",
            Op::PrOpenOnGithub => "open on GitHub",
            Op::PrSync => "sync with GitHub",
            Op::PrThreads => "threads",
            Op::PrToggleWalkthrough => "walkthrough",
            Op::ToggleViewed => "Toggle viewed",
            Op::ToggleLocalOnly => "Toggle local-only",
            Op::ShowOnGithub => "Open in GitHub",
            Op::WriteComment => match pr::comment_of(target) {
                Some(_) => "Reply",
                None => "Write a comment",
            },
            Op::WriteCommentWithLineText => "Write a comment starting with the line's text",
            Op::EditComment => "Edit comment",
            Op::CommentSubmit => "Save comment",
            Op::CommentNewline => "Insert newline",
            Op::CommentSubmitAndMessage => "Save comment and message agent",
            Op::OpenFile => "Open a file",
            Op::MessageAgent => "Send message to agent (@name)",
            Op::CancelAgent => "Cancel running agent",
            Op::RebaseAbort => "abort",
            Op::RebaseContinue => "continue",
            Op::RebaseElsewhere => "onto elsewhere",
            Op::RebaseAutosquash => "autosquash",
            Op::RebaseInteractive => "interactively",
            Op::RemoveRemote => "remove remote",
            Op::Rename => "Rename branch",
            Op::RenameRemote => "rename remote",
            Op::ShowRefs => "Show Refs",
            Op::ShowBindings => "Key bindings",
            Op::DescribeKey => "Describe a key",
            Op::Status => "Status",
            Op::Stash => "both",
            Op::StashApply => "apply",
            Op::StashIndex => "index",
            Op::StashWorktree => "worktree",
            Op::StashKeepIndex => "keeping index",
            Op::StashPop => "pop",
            Op::StashDrop => "drop",
            Op::RebaseTodoMoveUp => "Move up",
            Op::RebaseTodoMoveDown => "Move down",
            Op::RebaseTodoPick => TodoAction::Pick.keyword(),
            Op::RebaseTodoReword => TodoAction::Reword.keyword(),
            Op::RebaseTodoEdit => TodoAction::Edit.keyword(),
            Op::RebaseTodoSquash => TodoAction::Squash.keyword(),
            Op::RebaseTodoFixup => TodoAction::Fixup.keyword(),
            Op::RebaseTodoDrop => TodoAction::Drop.keyword(),
            Op::RebaseTodoStart => "Start rebase",
            Op::RendererFeatures => "Hotkeys",
            Op::RendererThemes => "Themes",
            Op::SelectCommit => "Select",
            Op::ToggleMenu => {
                if state.screens.last().unwrap().show_menu {
                    "Hide keys"
                } else {
                    "Show keys"
                }
            }
            Op::ResetSoft => "soft",
            Op::ResetMixed => "mixed",
            Op::ResetHard => "hard",
            Op::RevertAbort => "Abort",
            Op::RevertContinue => "Continue",
            Op::RevertCommit => "Revert commit(s)",
            Op::CherryPickAbort => "Abort",
            Op::CherryPickContinue => "Continue",
            Op::CherryPick => "Cherry-pick commit(s)",
            Op::Merge => "merge",
            Op::MergeAbort => "abort",
            Op::MergeContinue => "continue",
            Op::Stage => "Stage",
            Op::Unstage => "Unstage",
            Op::ToggleStage => "Toggle stage",
            Op::Show => "Show",
            Op::ShowOrUnfold => return show::show_or_unfold_label(state).into(),
            Op::ShowInAltEditor => "Show in alt editor",
            Op::Discard => match pr::comment_of(target) {
                Some((thread_id, comment_id))
                    if screen.threads().is_some_and(|t| {
                        t.is_commit_thread_first_comment(&thread_id, &comment_id)
                    }) =>
                {
                    "Dismiss thread"
                }
                Some(_) => "Delete comment",
                None => "Discard",
            },
            Op::Apply => match pr::comment_of(target) {
                Some(_) => "Reattach to commit",
                None => "Apply",
            },
            Op::Reverse => "Reverse",
            Op::CopyHash => "Copy hash",
            Op::DiffToHead => "Diff to HEAD",
            Op::ToggleImage => "Draw as image or code",
            Op::ImageLarger => "Larger",
            Op::ImageSmaller => "Smaller",
            Op::Blame => "Blame",
            Op::ToggleSection => {
                let screen = state.screens.last().unwrap();
                if screen.is_collapsed(screen.get_selected_item()) {
                    "Unfold"
                } else {
                    "Fold"
                }
            }
            Op::ToggleAllSections => "Fold all",
            Op::DiffContext => "Diff context",
            Op::WiderDiffContext => "Wider context",
            Op::NarrowerDiffContext => "Narrower context",
            Op::EditGitCommand => "Edit git command",
            Op::FilePatterns => "Files",
            Op::HideFile => "Hide file",
            Op::MoveUpLine => "Up line",
            Op::MoveDownLine => "Down line",
            Op::MoveUp => "Up",
            Op::MoveDown => "Down",
            Op::ExtendSelectionUp => "Select up",
            Op::ExtendSelectionDown => "Select down",
            Op::MovePrevSection => "Prev section",
            Op::MoveNextSection => "Next section",
            Op::MoveParentSection => "Parent section",
            Op::MoveTop => "Top",
            Op::MoveBottom => "Bottom",
            Op::HalfPageUp => "Scroll half page up",
            Op::HalfPageDown => "Scroll half page down",
            Op::FullPageUp => "Scroll page up",
            Op::FullPageDown => "Scroll page down",
            Op::ScrollViewUp => "Scroll view up",
            Op::ScrollViewDown => "Scroll view down",
            Op::Search => "Search",
            Op::SearchRepo => "Search repo",
            Op::SearchRgi => "Search repo with rgi",
            Op::CommandPalette => "Keys",
            Op::SearchBackward => "Search backward",
            Op::SearchNext => "Next match",
            Op::SearchPrevious => "Previous match",
            Op::Refresh => "Refresh",
            Op::Suspend => "Suspend",
            Op::Quit => "Quit/Close",
            Op::FoldOrBack => {
                let screen = state.screens.last().unwrap();
                if screen.has_unfolded_here() || screen.threads().is_some_and(|t| t.pr().is_some())
                {
                    "Fold"
                } else {
                    "Back"
                }
            }
            Op::OpenMenu(_) => "Submenu",
            Op::ToggleArg(name) => return name.clone().into(),
            Op::MoveToScreenLine(_) => "Move to line",
        }
        .into()
    }

    /// Whether a menu lists the op for the selected item: where it has an action and, in a
    /// read-only repository, does not write; but not where it would only fail or do nothing the
    /// user asked for, though a key bound to it still runs it to say why.
    pub(crate) fn listed(&self, state: &State) -> bool {
        let screen = state.screens.last().unwrap();
        let target = &screen.get_selected_item().data;
        let threads = screen.threads();
        !(state.read_only && self.writes())
            && self.action(target, screen).is_some()
            && (!self.is_pr_only() || threads.is_some_and(|t| t.pr().is_some()))
            && (!self.is_comment_op(target) || threads.is_some())
            && match self {
                Op::CancelAgent => !state.running_messages.is_empty(),
                Op::EditComment => pr::comment_of(target).is_some_and(|(thread_id, comment_id)| {
                    threads
                        .and_then(|t| t.comment(&thread_id, &comment_id))
                        .is_some_and(|comment| comment.editable)
                }),
                Op::Apply => pr::comment_of(target).is_none_or(|(thread_id, _)| {
                    threads.is_some_and(|t| t.is_commit_thread(&thread_id))
                }),
                Op::PrToggleWalkthrough => threads
                    .and_then(|t| t.pr())
                    .is_some_and(|pr| !pr.walkthroughs.borrow().is_empty()),
                _ => true,
            }
    }

    /// Whether the op is about comment threads, on `target`: a menu lists these apart, under
    /// Review or Threads.
    pub(crate) fn is_review_op(&self, target: &ItemData) -> bool {
        self.is_comment_op(target) || self.is_pr_only()
    }

    /// Whether the op acts on comments or threads on `target`. Discard on a comment deletes it,
    /// and apply reattaches a commit thread.
    fn is_comment_op(&self, target: &ItemData) -> bool {
        match self {
            Op::WriteComment
            | Op::WriteCommentWithLineText
            | Op::EditComment
            | Op::MessageAgent
            | Op::CancelAgent => true,
            Op::Discard | Op::Apply => pr::comment_of(target).is_some(),
            _ => false,
        }
    }

    /// Whether the op means something only on a GitHub PR, not on a local review or a file view.
    fn is_pr_only(&self) -> bool {
        matches!(
            self,
            Op::ToggleViewed | Op::ShowOnGithub | Op::ToggleLocalOnly
        )
    }

    /// Whether the op acts on the item under the cursor. A menu lists these under the item's
    /// kind, apart from the rest.
    pub(crate) fn is_target_op(&self) -> bool {
        matches!(
            self,
            Op::ToggleSection
                | Op::HideFile
                | Op::ToggleViewed
                | Op::ToggleLocalOnly
                | Op::ShowOnGithub
                | Op::WriteComment
                | Op::WriteCommentWithLineText
                | Op::EditComment
                | Op::MessageAgent
                | Op::CancelAgent
                | Op::Discard
                | Op::RebaseAutosquash
                | Op::RebaseTodoMoveUp
                | Op::RebaseTodoMoveDown
                | Op::RebaseTodoPick
                | Op::RebaseTodoReword
                | Op::RebaseTodoEdit
                | Op::RebaseTodoSquash
                | Op::RebaseTodoFixup
                | Op::RebaseTodoDrop
                | Op::RebaseTodoStart
                | Op::SelectCommit
                | Op::Show
                | Op::ShowOrUnfold
                | Op::ShowInAltEditor
                | Op::Stage
                | Op::Unstage
                | Op::ToggleStage
                | Op::Apply
                | Op::Reverse
                | Op::CopyHash
                | Op::DiffToHead
                | Op::ToggleImage
                | Op::Blame
        )
    }

    /// Whether the op changes the repository: its refs, index, worktree,
    /// remotes or stash. A menu whose ops all do counts as one.
    pub(crate) fn writes(&self) -> bool {
        match self {
            Op::OpenMenu(menu) => !matches!(
                menu,
                Menu::Root | Menu::Help | Menu::Log | Menu::CommitPicker | Menu::RebaseTodo
            ),
            Op::AddRemote
            | Op::Checkout
            | Op::CheckoutNewBranch
            | Op::Spinoff
            | Op::Delete
            | Op::Commit
            | Op::CommitAmend
            | Op::CommitExtend
            | Op::CommitFixup
            | Op::CommitInstantFixup
            | Op::FetchAll
            | Op::FetchPushRemote
            | Op::FetchUpstream
            | Op::FetchElsewhere
            | Op::PullFromPushRemote
            | Op::PullFromUpstream
            | Op::PullFromElsewhere
            | Op::PushToPushRemote
            | Op::PushToUpstream
            | Op::PushToElsewhere
            | Op::PrSync
            | Op::RebaseAbort
            | Op::RebaseContinue
            | Op::RebaseElsewhere
            | Op::RebaseAutosquash
            | Op::RebaseInteractive
            | Op::RemoveRemote
            | Op::Rename
            | Op::RenameRemote
            | Op::Stash
            | Op::StashApply
            | Op::StashIndex
            | Op::StashWorktree
            | Op::StashKeepIndex
            | Op::StashPop
            | Op::StashDrop
            | Op::ResetSoft
            | Op::ResetMixed
            | Op::ResetHard
            | Op::RevertAbort
            | Op::RevertContinue
            | Op::RevertCommit
            | Op::CherryPickAbort
            | Op::CherryPickContinue
            | Op::CherryPick
            | Op::Merge
            | Op::MergeAbort
            | Op::MergeContinue
            | Op::Stage
            | Op::Unstage
            | Op::ToggleStage
            | Op::Discard
            | Op::Apply
            | Op::Reverse => true,
            _ => false,
        }
    }

    /// The op's action on `target` in `screen`, or `None` where the op means nothing. A key
    /// bound to several ops runs the first that has an action, and the help lists only ops that
    /// have one.
    pub(crate) fn action(&self, target: &ItemData, screen: &Screen) -> Option<Action> {
        match self {
            Op::AddRemote => remote::add_remote(),
            Op::Checkout => branch::checkout(),
            Op::CheckoutNewBranch => branch::checkout_new_branch(),
            Op::Spinoff => branch::spinoff(target),
            Op::Delete => branch::delete(target),
            Op::Commit => commit::commit(),
            Op::CommitAmend => commit::commit_amend(),
            Op::CommitExtend => commit::commit_extend(),
            Op::CommitFixup => commit::commit_fixup(),
            Op::CommitInstantFixup => commit::commit_instant_fixup(),
            Op::FetchAll => fetch::fetch_all(),
            Op::FetchPushRemote => fetch::fetch_push_remote(),
            Op::FetchUpstream => fetch::fetch_upstream(),
            Op::FetchElsewhere => fetch::fetch_elsewhere(),
            Op::LogCurrent => log::log_current(),
            Op::LogOther => log::log_other(),
            Op::PullFromPushRemote => pull::pull_from_push_remote(),
            Op::PullFromUpstream => pull::pull_from_upstream(),
            Op::PullFromElsewhere => pull::pull_from_elsewhere(),
            Op::PushToPushRemote => push::push_to_push_remote(),
            Op::PushToUpstream => push::push_to_upstream(),
            Op::PushToElsewhere => push::push_to_elsewhere(),
            Op::PrCurrent => pr::pr_current(),
            Op::PrOpenOnGithub => pr::pr_open_on_github(),
            Op::PrSync => pr::pr_sync(),
            Op::PrThreads => pr::pr_threads(),
            Op::PrToggleWalkthrough => pr::pr_toggle_walkthrough(),
            Op::ToggleViewed => pr::toggle_viewed(target),
            Op::ToggleLocalOnly => pr::toggle_local_only(target),
            Op::ShowOnGithub => pr::show_on_github(target),
            Op::WriteComment => pr::write_comment(target, false),
            Op::WriteCommentWithLineText => pr::write_comment(target, true),
            Op::EditComment => pr::edit_comment(target),
            Op::CommentSubmit => pr::comment_submit(),
            Op::CommentNewline => pr::comment_newline(),
            Op::CommentSubmitAndMessage => pr::comment_submit_and_message(),
            Op::OpenFile => pr::open_file(target),
            Op::MessageAgent => pr::message_agent(target),
            Op::CancelAgent => pr::cancel_agent(target),
            Op::RebaseAbort => rebase::rebase_abort(),
            Op::RebaseContinue => rebase::rebase_continue(),
            Op::RebaseElsewhere => rebase::rebase_elsewhere(target),
            Op::RebaseAutosquash => rebase::rebase_autosquash(target),
            Op::RebaseInteractive => rebase::rebase_interactive(target),
            Op::RemoveRemote => remote::remove_remote(),
            Op::Rename => branch::rename(target),
            Op::RenameRemote => remote::rename_remote(),
            Op::ShowRefs => show_refs::show_refs(),
            Op::ShowBindings => show_bindings::show_bindings(),
            Op::DescribeKey => show_bindings::describe_key(),
            Op::Status => status::status(),
            Op::Stash => stash::stash(),
            Op::StashApply => stash::stash_apply(),
            Op::StashIndex => stash::stash_index(),
            Op::StashWorktree => stash::stash_worktree(),
            Op::StashKeepIndex => stash::stash_keep_index(),
            Op::StashPop => stash::stash_pop(),
            Op::StashDrop => stash::stash_drop(),
            Op::RebaseTodoMoveUp => rebase_todo::move_entry(target, -1),
            Op::RebaseTodoMoveDown => rebase_todo::move_entry(target, 1),
            Op::RebaseTodoPick => rebase_todo::set_action(target, TodoAction::Pick),
            Op::RebaseTodoReword => rebase_todo::set_action(target, TodoAction::Reword),
            Op::RebaseTodoEdit => rebase_todo::set_action(target, TodoAction::Edit),
            Op::RebaseTodoSquash => rebase_todo::set_action(target, TodoAction::Squash),
            Op::RebaseTodoFixup => rebase_todo::set_action(target, TodoAction::Fixup),
            Op::RebaseTodoDrop => rebase_todo::set_action(target, TodoAction::Drop),
            Op::RebaseTodoStart => rebase_todo::start(target),
            Op::RendererFeatures => editor::renderer_features(),
            Op::RendererThemes => editor::renderer_themes(),
            Op::SelectCommit => editor::select_commit(target),
            Op::ToggleMenu => editor::toggle_menu(),
            Op::ResetSoft => reset::reset_soft(),
            Op::ResetMixed => reset::reset_mixed(),
            Op::ResetHard => reset::reset_hard(),
            Op::RevertAbort => revert::revert_abort(),
            Op::RevertContinue => revert::revert_continue(),
            Op::RevertCommit => revert::revert_commit(),
            Op::CherryPickAbort => cherry_pick::cherry_pick_abort(),
            Op::CherryPickContinue => cherry_pick::cherry_pick_continue(),
            Op::CherryPick => cherry_pick::cherry_pick(target),
            Op::Merge => merge::merge(target),
            Op::MergeAbort => merge::merge_abort(),
            Op::MergeContinue => merge::merge_continue(),
            Op::Stage => stage::stage(target),
            Op::Unstage => unstage::unstage(target),
            Op::ToggleStage => stage::toggle_stage(target),
            Op::Show => show::show(target),
            Op::ShowOrUnfold => show::show_or_unfold(target),
            Op::ShowInAltEditor => show::show_in_alt_editor(target),
            Op::Discard => discard::discard(target),
            Op::Apply => apply::apply(target),
            Op::Reverse => reverse::reverse(target),
            Op::CopyHash => copy_hash::copy_hash(target),
            Op::DiffToHead => show::diff_to_head(target),
            Op::ToggleImage => image::toggle_image(target),
            Op::ImageLarger => image::resize(screen, true),
            Op::ImageSmaller => image::resize(screen, false),
            Op::Blame => blame::blame(target),
            Op::ToggleSection => editor::toggle_section(target),
            Op::ToggleAllSections => editor::toggle_all_sections(),
            Op::DiffContext => editor::diff_context(screen),
            Op::WiderDiffContext => editor::step_diff_context(screen, true),
            Op::NarrowerDiffContext => editor::step_diff_context(screen, false),
            Op::EditGitCommand => editor::edit_git_command(),
            Op::FilePatterns => editor::file_patterns(),
            Op::HideFile => editor::hide_file(target),
            Op::MoveUpLine => editor::move_up_line(),
            Op::MoveDownLine => editor::move_down_line(),
            Op::MoveUp => editor::move_up(),
            Op::MoveDown => editor::move_down(),
            Op::ExtendSelectionUp => editor::extend_selection(false),
            Op::ExtendSelectionDown => editor::extend_selection(true),
            Op::MovePrevSection => editor::move_prev_section(),
            Op::MoveNextSection => editor::move_next_section(),
            Op::MoveParentSection => editor::move_parent_section(),
            Op::MoveTop => editor::move_top(),
            Op::MoveBottom => editor::move_bottom(),
            Op::HalfPageUp => editor::half_page_up(),
            Op::HalfPageDown => editor::half_page_down(),
            Op::FullPageUp => editor::full_page_up(),
            Op::FullPageDown => editor::full_page_down(),
            Op::ScrollViewUp => editor::scroll_view_up(),
            Op::ScrollViewDown => editor::scroll_view_down(),
            Op::Search => search::search(),
            Op::SearchRepo => search::search_repo(),
            Op::SearchRgi => search::search_rgi(),
            Op::CommandPalette => search::command_palette(),
            Op::SearchBackward => search::search_backward(),
            Op::SearchNext => search::search_next(),
            Op::SearchPrevious => search::search_previous(),
            Op::Refresh => editor::refresh(),
            Op::Suspend => editor::suspend(),
            Op::Quit => editor::quit(),
            Op::FoldOrBack => editor::fold_or_back(),
            Op::OpenMenu(menu) => editor::open_menu(*menu),
            Op::ToggleArg(name) => editor::toggle_arg(name),
            Op::MoveToScreenLine(line) => editor::move_to_screen_line(*line),
        }
    }
}

impl Display for Menu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Menu::Root => "Root",
            Menu::Branch => "Branch",
            Menu::Commit => "Commit",
            Menu::CommitPicker => "Select commit",
            Menu::Fetch => "Fetch",
            Menu::Help => "Help",
            Menu::Log => "Log",
            Menu::Merge => "Merge",
            Menu::Remote => "Remote",
            Menu::Pull => "Pull",
            Menu::Push => "Push",
            Menu::Pr => "Review",
            Menu::CommentEditor => "Comment editor",
            Menu::Rebase => "Rebase",
            Menu::RebaseTodo => "Rebase todo",
            Menu::Reset => "Reset",
            Menu::Revert => "Revert",
            Menu::CherryPick => "Cherry-pick",
            Menu::Stash => "Stash",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ref_choices_basic_sorting() {
        // Test that items are sorted as: default -> branches -> tags -> remotes
        let refs = &[
            Ref::Tag("v1.0.0".to_string()),
            Ref::Remote("origin/main".to_string()),
            Ref::Head("feature".to_string()),
            Ref::Head("main".to_string()),
            Ref::Tag("v2.0.0".to_string()),
        ];

        let choices = ref_choices(refs, None, None);

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        // Order is preserved from input
        assert_eq!(
            items,
            &[
                "tag: v1.0.0",
                "origin/main",
                "feature",
                "main",
                "tag: v2.0.0"
            ]
        )
    }

    #[test]
    fn test_ref_choices_empty_list() {
        let choices = ref_choices(&[], None, None);

        assert!(choices.is_empty());
    }

    #[test]
    fn test_ref_choices_with_default() {
        // Test that default ref is shown first
        let refs = &[
            Ref::Head("feature".to_string()),
            Ref::Head("main".to_string()),
            Ref::Tag("v1.0.0".to_string()),
        ];

        let default = Some(Rev::Ref(Ref::Head("main".to_string())));
        let choices = ref_choices(refs, None, default.as_ref());

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        // Default should be first, then remaining in input order
        assert_eq!(&items, &["main", "feature", "tag: v1.0.0"]);
    }

    #[test]
    fn test_ref_choices_exclude_ref() {
        // Test that excluded ref is not shown
        let refs = &[
            Ref::Head("feature".to_string()),
            Ref::Head("main".to_string()),
            Ref::Tag("v1.0.0".to_string()),
        ];

        let choices = ref_choices(refs, Some(&Ref::Head("main".to_string())), None);

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        // main should be excluded
        assert_eq!(&items, &["feature", "tag: v1.0.0"])
    }

    #[test]
    fn test_ref_choices_duplicate_names() {
        // Tag and branch with same name are disambiguated by "tag: " prefix
        let refs = &[
            Ref::Head("v1.0.0".to_string()),
            Ref::Tag("v1.0.0".to_string()),
            Ref::Head("main".to_string()),
        ];

        let choices = ref_choices(refs, None, None);

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        assert_eq!(&items, &["v1.0.0", "tag: v1.0.0", "main"])
    }

    #[test]
    fn test_ref_choices_duplicate_with_default() {
        // Tag default shown with "tag: " prefix
        let refs = &[
            Ref::Head("v1.0.0".to_string()),
            Ref::Tag("v1.0.0".to_string()),
            Ref::Head("main".to_string()),
        ];

        let choices = ref_choices(refs, None, Some(&Rev::Ref(Ref::Tag("v1.0.0".to_string()))));

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        assert_eq!(items, &["tag: v1.0.0", "v1.0.0", "main"])
    }

    #[test]
    fn test_ref_choices_exclude_and_default_same() {
        // Test when exclude and default are the same
        // The implementation adds default first, then filters exclude from remaining items
        // So if default == exclude, default is still added, then exclude filters it from the rest
        let refs = &[
            Ref::Head("feature".to_string()),
            Ref::Head("main".to_string()),
        ];

        let choices = ref_choices(
            refs,
            Some(&Ref::Head("main".to_string())),
            Some(&Rev::Ref(Ref::Head("main".to_string()))),
        );

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        // Default is added first, then exclude filters remaining items
        // So we get: main (default) + feature (not excluded)
        assert_eq!(&items, &["main", "feature"])
    }

    #[test]
    fn test_ref_choices_exclude_tag_sibling() {
        // If branch is excluded, remaining tag still shows "tag: " prefix
        let refs = &[
            Ref::Head("v1.0.0".to_string()),
            Ref::Tag("v1.0.0".to_string()),
        ];

        let choices = ref_choices(refs, Some(&Ref::Head("v1.0.0".to_string())), None);

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        assert_eq!(&items, &["tag: v1.0.0"]);
    }

    #[test]
    fn test_ref_choices_remote_tracking_default() {
        let refs = &[
            Ref::Head("main".to_string()),
            Ref::Remote("origin/main".to_string()),
            Ref::Remote("origin/feature".to_string()),
        ];

        let choices = ref_choices(
            refs,
            None,
            Some(&Rev::Ref(Ref::Remote("origin/main".to_string()))),
        );

        let items: Vec<_> = choices.iter().map(|c| c.display.as_str()).collect();

        // Default remote-tracking branch shown first as shorthand, then remaining
        assert_eq!(&items, &["origin/main", "main", "origin/feature"]);
    }
}
