//! The icons of projects over the connection.

use corso_client::Failure;
use corso_network::Client;
use corso_protocol::{ProjectIconGetRequest, ProjectIconRequest, ProjectIconResponsePayloadIcon};
use corso_screens::{Answer, HasIcons, IconOf, ProjectIcon};

use crate::daemon::Shared;

/// The feature of a daemon that takes icons for its projects.
pub(crate) const CUSTOM_ICONS: &str = "projectCustomIcon";

impl HasIcons for Shared {
    fn project_icon(&self, of: IconOf) -> Answer<Option<ProjectIcon>> {
        let client = self.client.clone();
        Box::pin(async move {
            let (icon, error) = match of {
                IconOf::Project(project_id) => {
                    let asked = ProjectIconGetRequest {
                        r#type: Default::default(),
                        project_id,
                        request_id: String::new(),
                    };
                    let answer = client.ask(asked).await?;
                    (answer.payload.icon.clone(), answer.payload.error.clone())
                }
                IconOf::Folder(cwd) => return folder_icon(&client, cwd).await,
            };
            read(icon, error)
        })
    }
}

/// The icon that the daemon finds in a folder, which may not be a project.
pub(crate) async fn folder_icon(
    client: &Client,
    cwd: String,
) -> Result<Option<ProjectIcon>, Failure> {
    let asked = ProjectIconRequest {
        r#type: Default::default(),
        cwd,
        request_id: String::new(),
    };
    let answer = client.ask(asked).await?;
    read(answer.payload.icon.clone(), answer.payload.error.clone())
}

fn read(
    icon: Option<ProjectIconResponsePayloadIcon>,
    error: Option<String>,
) -> Result<Option<ProjectIcon>, Failure> {
    if let Some(error) = error.filter(|error| !error.is_empty()) {
        return Err(Failure::Refused {
            error,
            code: None,
            request: None,
            in_answer: true,
        });
    }
    Ok(icon.map(|icon| ProjectIcon {
        mime: icon.mime_type,
        data: icon.data,
    }))
}
