//! Unlocked fork: text in a small in-memory image, read with Apple Vision. The image is handed
//! to Vision as encoded bytes in memory; nothing touches the disk.

use image::RgbaImage;

use super::speaking_tiles::ReadLine;

#[cfg(target_os = "macos")]
pub fn read_lines(image: &RgbaImage) -> Result<Vec<ReadLine>, String> {
    use std::io::Cursor;

    use objc2::{AllocAnyThread, rc::Retained};
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    if image.width() == 0 || image.height() == 0 {
        return Ok(Vec::new());
    }
    let mut encoded = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;

    objc2::rc::autoreleasepool(|_| {
        let data = NSData::with_bytes(&encoded);
        let options = NSDictionary::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );
        // SAFETY: a plain Vision request, created and used on this thread.
        let request = unsafe { VNRecognizeTextRequest::init(VNRecognizeTextRequest::alloc()) };
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(false);
        let languages: Vec<Retained<NSString>> = ["en-US", "pt-BR", "it-IT"]
            .into_iter()
            .map(NSString::from_str)
            .collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
        let as_request: Retained<VNRequest> =
            Retained::into_super(Retained::into_super(request.clone()));
        handler
            .performRequests_error(&NSArray::from_retained_slice(&[as_request]))
            .map_err(|error| error.localizedDescription().to_string())?;
        let Some(results) = request.results() else {
            return Ok(Vec::new());
        };
        let mut lines = Vec::new();
        for observation in results.iter() {
            let Some(candidate) = observation.topCandidates(1).firstObject() else {
                continue;
            };
            // SAFETY: a geometry getter on a finished observation.
            let bounds = unsafe { observation.boundingBox() };
            lines.push(ReadLine {
                text: candidate.string().to_string(),
                x: bounds.origin.x,
                y: bounds.origin.y,
            });
        }
        Ok(lines)
    })
}

#[cfg(not(target_os = "macos"))]
pub fn read_lines(_image: &RgbaImage) -> Result<Vec<ReadLine>, String> {
    Err("reading text on screen is not supported on this platform".to_string())
}
