use super::Action;
use crate::{
    Res,
    app::{App, PromptParams},
    error::Error,
    finder::Choice,
    git::{
        self, does_branch_exist, get_current_branch, get_current_branch_name, is_branch_merged,
        remote::get_branch_upstream,
    },
    item_data::{ItemData, Ref, Rev},
    menu::arg::Arg,
    term::Term,
};
use std::{process::Command, rc::Rc};

pub(crate) fn init_args() -> Vec<Arg> {
    vec![]
}

pub(crate) fn checkout() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let default = app.selected_rev();
        super::choose_rev(
            app,
            term,
            "Checkout",
            default,
            Rc::new(|app, term, rev| checkout_rev(app, term, &rev)),
        )
    }))
}

fn checkout_rev(app: &mut App, term: &mut Term, rev: &str) -> Res<()> {
    if let Some(selector) = pr_selector(rev) {
        return checkout_github_pr(app, term, selector);
    }
    let mut cmd = Command::new("git");
    cmd.args(["checkout", rev]);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

/// If `rev` is a `#<number>` PR reference or a GitHub PR URL (`https://.../pull/<number>`),
/// return the selector to pass to `GitHub::pr`. Bare numbers are NOT treated as PRs because they
/// can collide with short commit hashes or branch names.
fn pr_selector(rev: &str) -> Option<&str> {
    let trimmed = rev.trim();
    if let Some(num) = trimmed.strip_prefix('#')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(num);
    }
    if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && trimmed.contains("/pull/")
    {
        return Some(trimmed);
    }
    None
}

pub(crate) fn checkout_github_pr(app: &mut App, term: &mut Term, selector: &str) -> Res<()> {
    let repo = app.state.repo()?;
    let workdir = repo.workdir().ok_or(Error::NoRepoWorkdir)?;
    let uncommitted = git::status(workdir)?
        .files
        .iter()
        .any(|file| file.status_code != ['?', '?']);
    if uncommitted {
        return Err(Error::PrCheckoutDirty);
    }
    let github = std::sync::Arc::clone(&app.state.github);
    let pr = github.pr(Some(selector))?;
    app.run_cmd(term, &[], github.checkout(&pr))?;
    app.display_info(format!("Checked out PR #{}", pr.number));
    Ok(())
}

pub(crate) fn checkout_new_branch() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let branch_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Create and checkout branch".into(),
                ..Default::default()
            },
        )?;

        checkout_new_branch_prompt_update(app, term, &branch_name)?;
        Ok(())
    }))
}

fn checkout_new_branch_prompt_update(app: &mut App, term: &mut Term, branch_name: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["checkout", "-b", branch_name]);
    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

pub(crate) fn delete(target: &ItemData) -> Option<Action> {
    let default = target.rev();

    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let head = git::head_ref(&*app.state.repo()?)?;
        choose_branch(
            app,
            term,
            "Delete",
            default.clone(),
            head,
            Rc::new(|app, term, branch_name| delete_branch(app, term, &branch_name)),
        )
    }))
}

/// Open a finder asking `prompt` for one of the repository's local branches, `default` first and
/// `exclude` left out; `chosen` is done with it.
fn choose_branch(
    app: &mut App,
    term: &mut Term,
    prompt: &str,
    default: Option<Rev>,
    exclude: Option<Ref>,
    chosen: crate::finder::Chosen,
) -> Res<()> {
    let choices = branch_choices(
        &git::branches(&*app.state.repo()?, None)?,
        exclude.as_ref(),
        default.as_ref(),
    );
    crate::finder::choose(app, term, prompt, choices, false, chosen)
}

/// The local branches among `refs` by shorthand name, `default` first, without `exclude`.
fn branch_choices(refs: &[Ref], exclude: Option<&Ref>, default: Option<&Rev>) -> Vec<Choice> {
    let default_name = default.map(|r| r.shorthand().to_string());
    let exclude_name = exclude.map(|r| r.shorthand().to_string());
    default_name
        .iter()
        .map(|name| Choice::new(name.clone(), name.clone()))
        .chain(
            refs.iter()
                .filter(|r| matches!(r, Ref::Head(_)))
                .filter(|r| exclude_name.as_deref().is_none_or(|e| e != r.shorthand()))
                .filter(|r| default_name.as_deref().is_none_or(|d| d != r.shorthand()))
                .map(|r| Choice::new(r.shorthand(), r.shorthand())),
        )
        .collect()
}

pub fn delete_branch(app: &mut App, term: &mut Term, branch_name: &str) -> Res<()> {
    if branch_name.is_empty() {
        return Err(Error::BranchNameRequired);
    }

    let repo = app.state.repo()?;
    if get_current_branch_name(&repo).unwrap() == branch_name {
        return Err(Error::CannotDeleteCurrentBranch);
    }

    let mut cmd = Command::new("git");
    cmd.args(["branch", "-d"]);

    if !is_branch_merged(&repo, branch_name).unwrap_or(false) {
        app.confirm(term, "Branch is not fully merged. Really delete? [y/n]")?;
        cmd.arg("-f");
    }

    cmd.arg(branch_name);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

pub(crate) fn rename(target: &ItemData) -> Option<Action> {
    let default = target.rev();

    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        choose_branch(
            app,
            term,
            "Rename branch",
            default.clone(),
            None,
            Rc::new(|app, term, old_name| {
                let new_name = app.prompt(
                    term,
                    &PromptParams {
                        prompt: "Rename branch to".into(),
                        ..Default::default()
                    },
                )?;
                if new_name.is_empty() {
                    return Err(Error::BranchNameRequired);
                }
                rename_branch(app, term, &old_name, &new_name)
            }),
        )
    }))
}

pub fn rename_branch(app: &mut App, term: &mut Term, old_name: &str, new_name: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["branch", "-m", old_name, new_name]);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

pub(crate) fn spinoff(target: &ItemData) -> Option<Action> {
    let default = match target {
        ItemData::Reference {
            kind: Ref::Head(branch),
            ..
        } => Some(branch.clone()),
        _ => None,
    };

    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let default = default.clone();

        let new_branch_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Name for new branch".into(),
                create_default_value: Box::new(move |_| default.clone()),
                ..Default::default()
            },
        )?;

        if new_branch_name.is_empty() {
            return Err(Error::BranchNameRequired);
        }

        let repo = app.state.repo()?;
        if does_branch_exist(&repo, &new_branch_name)? {
            return Err(Error::SpinoffBranchExists(new_branch_name.to_string()));
        }

        let current_branch = get_current_branch(&repo)?;
        let current_branch_name = get_current_branch_name(&repo)?;

        if current_branch_name == new_branch_name {
            return Err(Error::CannotSpinoffCurrentBranch);
        }

        let base_commit_oid = repo.head().map_err(Error::GetHead)?.target();

        let upstream_branch_commit_oid = get_branch_upstream(&current_branch)?
            .map(|branch| branch.into_reference())
            .map(|x| x.target());

        drop(current_branch);

        // Checkout new branch
        let mut cmd = Command::new("git");
        cmd.args(["checkout", "-b", &new_branch_name]);
        app.run_cmd(term, &[], cmd)?;

        let Some(upstream_branch_commit_oid) = upstream_branch_commit_oid else {
            app.display_info(format!("Branch {current_branch_name} not changed"));
            return Ok(());
        };

        if base_commit_oid == upstream_branch_commit_oid {
            app.display_info(format!("Branch {current_branch_name} not changed"));
            return Ok(());
        }

        let base_oid = base_commit_oid.ok_or(Error::BaseCommitOid)?;
        let upstream_oid = upstream_branch_commit_oid.ok_or(Error::UpstreamCommitOid)?;
        let merge_base = &repo.merge_base(base_oid, upstream_oid).unwrap();

        let mut cmd = Command::new("git");
        cmd.args([
            "update-ref",
            "-m",
            &format!(r##""reset: moving to {merge_base}""##),
            &format!("refs/heads/{current_branch_name}"),
            &merge_base.to_string(),
        ]);
        app.run_cmd(term, &[], cmd)?;

        app.display_info(format!(
            "Branch {current_branch_name} was reset to {merge_base}"
        ));

        Ok(())
    }))
}
