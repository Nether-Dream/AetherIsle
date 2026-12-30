//! AetherIsle · ND-Astralan · 2026-12-30
//! 只识别工具协议中的图文块。原始结果留在会话里，显示、摘要、请求各自取需要的部分。
use crate::InputAttachment;
use serde_json::Value;

#[ derive( Debug, PartialEq ) ]
pub enum ToolPart {
    Text( String ),
    Image( InputAttachment ),
}

pub struct ToolMedia {
    pub parts: Vec< ToolPart >,
}

impl ToolMedia {
    // 兼容已有 MCP 结果以及从外部会话转换来的同格式结果，不把普通文字猜成路径或网址。
    pub fn parse( content: &str ) -> Option< Self > {
        let source = content.trim_start();
        if !source.starts_with( [ '{', '[' ] ) || !source.contains( "image" ) { return None; }
        let Ok( mut value ) = serde_json::from_str::< Value >( source ) else { return None; };
        let blocks = match &mut value {
            Value::Object( fields ) => fields.get_mut( "content" ),
            Value::Array( _ ) => Some( &mut value ),
            _ => None,
        };
        let Some( Value::Array( blocks ) ) = blocks else { return None; };
        if !blocks.iter().any( |b| b["type"] == "image" ) { return None; }
        let mut parts = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some( "text" ) => if let Some( text ) = block["text"].as_str() { parts.push( ToolPart::Text( text.into() ) ); },
                Some( "image" ) => {
                    let mime_type = block["mimeType"].as_str().or_else( || block["mime_type"].as_str() );
                    if let ( Some( mime @ ( "image/png" | "image/jpeg" | "image/gif" | "image/webp" ) ), Some( data ) ) = ( mime_type, block["data"].as_str() )
                        && !data.is_empty() && data != "[redacted]" {
                        parts.push( ToolPart::Image( InputAttachment::Image { mime_type: mime.into(), data: data.into() } ) );
                    } else {
                        parts.push( ToolPart::Text( "[工具图片不可用]".into() ) );
                    }
                },
                _ => parts.push( ToolPart::Text( "[其他工具内容保留在完整记录中]".into() ) ),
            }
        }
        Some( Self { parts } )
    }

    pub fn images( &self ) -> impl Iterator< Item = &InputAttachment > {
        self.parts.iter().filter_map( |part| match part { ToolPart::Image( file ) => Some( file ), _ => None } )
    }

    pub fn text( &self ) -> String {
        self.parts.iter().map( |part| match part {
            ToolPart::Text( text ) => text.as_str(),
            ToolPart::Image( _ ) => "[工具图片，原图保存在会话中]",
        } ).collect::< Vec< _ > >().join( "\n" )
    }
}
